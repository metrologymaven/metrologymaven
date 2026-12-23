#!/usr/bin/env python3
"""The area of every torus face of STEP files: the kernel (examples/torus_faces.rs of fid-io-step) against Open
CASCADE. Prints the faces that differ by more than 2 %, and the counts per file.

    python -I torus_faces.py PATH/TO/torus_faces FILE...
"""

import json
import math
import subprocess
import sys
from pathlib import Path


def reference(path):
    """`[(area in mm2, edges used twice, corners in mm)]` of the torus faces, in the order of the file."""
    from OCP.BRep import BRep_Tool
    from OCP.BRepAdaptor import BRepAdaptor_Surface
    from OCP.BRepGProp import BRepGProp
    from OCP.GeomAbs import GeomAbs_Torus
    from OCP.GProp import GProp_GProps
    from OCP.STEPControl import STEPControl_Reader
    from OCP.TopAbs import TopAbs_EDGE, TopAbs_FACE, TopAbs_VERTEX
    from OCP.TopExp import TopExp_Explorer
    from OCP.TopoDS import TopoDS

    def of(shape, kind):
        e = TopExp_Explorer(shape, kind)
        while e.More():
            yield e.Current()
            e.Next()

    def cast(shape, kind):
        return getattr(TopoDS, kind + "_s", None)(shape) if hasattr(TopoDS, kind + "_s") else getattr(TopoDS, kind)(shape)

    reader = STEPControl_Reader()
    reader.ReadFile(str(path))
    reader.TransferRoots()
    found = []
    for shape in of(reader.OneShape(), TopAbs_FACE):
        face = cast(shape, "Face")
        if BRepAdaptor_Surface(face).GetType() != GeomAbs_Torus:
            continue
        sizes, edges = GProp_GProps(), list(of(face, TopAbs_EDGE))
        BRepGProp.SurfaceProperties_s(face, sizes, 1e-6)
        twice = sum(1 for n, a in enumerate(edges) if any(a.IsSame(b) for b in edges[:n]))
        corners = [BRep_Tool.Pnt_s(cast(v, "Vertex")) for v in of(face, TopAbs_VERTEX)]
        found.append((sizes.Mass(), twice, [(p.X(), p.Y(), p.Z()) for p in corners]))
    return found


def apart(points, corners):
    """How far the farthest of `points` is from its nearest corner."""
    if not points or not corners:
        return math.inf
    return max(min(math.dist(p, q) for q in corners) for p in points)


def pairs(ours, theirs):
    """`{face: reference or None}`: the reference face with the same corners; of several, the next one in the file."""
    left, out = list(theirs), {}
    for k, r in ours.items():
        points = r.get("starts_mm", [])
        off, at = min(((apart(points, t[2]), n) for n, t in enumerate(left)), default=(math.inf, 0))
        out[k] = left[at] if off < 0.2 else None
        if out[k] is not None:
            left.pop(at)
    return out, left


def cut(seams):
    """Whether a part of a seam circle is not an edge of the face."""
    length = {}
    for u0, u1, v0, v1 in seams:
        k = 0 if u1 - u0 > v1 - v0 else 1
        length[k] = length.get(k, 0.0) + max(u1 - u0, v1 - v0)
    return any(1e-6 < x < math.tau - 1e-6 for x in length.values())


def main():
    binary, *files = sys.argv[1:]
    for path in files:
        text = subprocess.run([binary, path], capture_output=True, text=True, check=True).stdout
        rows = list(map(json.loads, text.splitlines()))
        for r in rows:
            if "face" not in r:
                print(f"  {Path(path).stem}: {r}")
        ours = {int(r["face"].strip("#")): r for r in rows if "face" in r}
        theirs, name = reference(path), Path(path).stem
        pair, left = pairs(ours, theirs)
        with_seam = sum(1 for r in ours.values() if r.get("seams"))
        partly = [k for k, r in ours.items() if cut(r.get("seams", []))]
        differ, worst = 0, 0.0
        for k, r in ours.items():
            t = pair[k]
            if t is None or "error" in r:
                differ += 1
                print(f"  {name} #{k}: ours {r.get('error', r.get('area_mm2'))}, Open CASCADE {t and t[0]}")
                continue
            off = abs(r["area_mm2"] - t[0]) / t[0]
            worst = max(worst, off)
            if off > 0.02 or r["not_told_mm2"] > 0.02 * t[0]:
                differ += 1
                print(f"  {name} #{k}: ours {r['area_mm2']:.4f} mm2 (not told {r['not_told_mm2']:.4f}), "
                      f"Open CASCADE {t[0]:.4f} mm2, seams {r['seams']}")
        for t in left:
            print(f"  {name}: only in Open CASCADE: {t[0]:.4f} mm2 at {t[2][:1]}")
        print(f"{name}: {len(ours)} torus faces, {len(theirs)} in Open CASCADE, {with_seam} with a seam, "
              f"{len(partly)} with a partly cut seam {partly}, {differ} differ, worst {worst * 100:.3f} %", flush=True)


if __name__ == "__main__":
    main()
