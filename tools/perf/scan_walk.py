#!/usr/bin/env python3
"""A whole inspection of a large made scan with the program, every call timed, with its peak memory.

The part is a box of 60 x 40 x 20 mm with a bump of 0.3 mm; the scan is turned, moved and has a scatter of 5 um. It is no
file of a real scanner. The same cell always gives the same files.

    python3 tools/perf/scan_walk.py files <folder> <cell mm>
        only writes nominal.3mf, scan.3mf and scan.stl. Cell 1: 8,802 points; 0.17: 304,680; 0.1: 880,002.
    unshare -m python3 tools/perf/scan_walk.py walk <fid program> <cell mm> <new folder>
        also makes the project <new folder>/work/first and goes from the import to the report. It needs Linux and a
        mount namespace of its own (`unshare -rm` without root), in which it shows the program its approved folders in
        place of /etc. Results: <new folder>/times.json, and a table.
"""

import json
import math
import os
import random
import struct
import subprocess
import sys
import time
import zipfile
from pathlib import Path

SIZE = (60, 40, 20)
XML = '<?xml version="1.0" encoding="UTF-8"?>\n'
NS = "http://schemas.openxmlformats.org/package/2006"
TYPES = (
    f'{XML}<Types xmlns="{NS}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-'
    'package.relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-'
    '3dmodel+xml"/></Types>'
)
RELS = (
    f'{XML}<Relationships xmlns="{NS}/relationships"><Relationship Id="rel0" Target="/3D/3dmodel.model" '
    'Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>'
)
COLOURS = {
    "mode": "stepped", "edges_m": ["-0.0005", "-0.0002", "0.0002", "0.0005"], "display_unit": "mm",
    "palette": {"id": "pal.step.cvd", "version": 1}, "out_of_range": "clamp_hatch",
}


def boxed(cell, put):
    """The surface of the box in triangles with edges of about `cell`; `put` moves its points."""
    n = [max(1, round(s / cell)) for s in SIZE]
    ids, points, triangles = {}, [], []

    def number(at):
        if at not in ids:
            ids[at] = len(points)
            points.append(put(tuple(SIZE[k] * at[k] / n[k] for k in range(3))))
        return ids[at]

    for a, b, c in ((0, 1, 2), (1, 2, 0), (2, 0, 1)):
        for i in range(n[a]):
            for j in range(n[b]):
                for top in (0, n[c]):
                    corners = []
                    for u, v in ((i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)):
                        at = [0, 0, 0]
                        at[a], at[b], at[c] = u, v, top
                        corners.append(number(tuple(at)))
                    p, q, r, s = corners
                    triangles += [(p, q, r), (p, r, s)] if top else [(p, r, q), (p, s, r)]
    return points, triangles


def scanner():
    """Where the scanner saw a place of the part."""
    chance = random.Random(7)
    a, b = math.radians(4), math.radians(-3)

    def seen(p):
        x, y, z = (v + 0.005 * chance.uniform(-1, 1) for v in p)
        far = math.hypot(p[0] - 40, p[1] - 25) / 5
        if p[2] == SIZE[2] and far < 1:
            z += 0.3 * math.cos(far * math.pi / 2) ** 2
        x, y = x * math.cos(a) - y * math.sin(a), x * math.sin(a) + y * math.cos(a)
        y, z = y * math.cos(b) - z * math.sin(b), y * math.sin(b) + z * math.cos(b)
        return x + 1.5, y - 0.8, z + 0.6

    return seen


def write_3mf(path, mesh):
    points = "".join(f'<vertex x="{x:.6f}" y="{y:.6f}" z="{z:.6f}"/>' for x, y, z in mesh[0])
    faces = "".join(f'<triangle v1="{a}" v2="{b}" v3="{c}"/>' for a, b, c in mesh[1])
    model = (
        f'{XML}<model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">'
        f'<resources><object id="1" type="model"><mesh><vertices>{points}</vertices><triangles>{faces}</triangles></mesh>'
        '</object></resources><build><item objectid="1"/></build></model>'
    )
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as out:
        for name, text in (("[Content_Types].xml", TYPES), ("_rels/.rels", RELS), ("3D/3dmodel.model", model)):
            out.writestr(zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0)), text, zipfile.ZIP_DEFLATED)


def write_stl(path, mesh):
    points, triangles = mesh
    with open(path, "wb") as out:
        out.write(b"\0" * 80 + struct.pack("<I", len(triangles)))
        for a, b, c in triangles:
            out.write(struct.pack("<12fH", 0, 0, 0, *points[a], *points[b], *points[c], 0))


def files(folder, cell):
    folder.mkdir(parents=True, exist_ok=True)
    scan = boxed(cell, scanner())
    write_3mf(folder / "nominal.3mf", boxed(1000, lambda p: p))
    write_3mf(folder / "scan.3mf", scan)
    write_stl(folder / "scan.stl", scan)
    return len(scan[0]), len(scan[1])


class Walk:
    def __init__(self, program, base):
        self.program, self.base, self.log = program, base, []
        for name in ("etc/fiducial", "home", "work"):
            (base / name).mkdir(parents=True)
        roots = [
            {"id": "work", "kind": "export", "path": str(base / "work")},
            {"id": "in", "kind": "import", "path": str(base / "in")},
        ]
        settings = {"format": "fid-settings/1", "values": {"bus.fs_roots": roots}}
        (base / "etc/fiducial/settings.json").write_text(json.dumps(settings), encoding="utf-8")
        subprocess.run(["mount", "--bind", str(base / "etc"), "/etc"], check=True)

    def fid(self, step, *args, project="root:work/first"):
        env = {"HOME": str(self.base / "home"), "PATH": os.environ["PATH"]}
        if project:
            env["FID_PROJECT"] = project
        # A program of its own between this one and `fid`, or the peak memory would be at least that of this one.
        note = self.base / "memory"
        cmd = ["/usr/bin/time", "-f", "%M", "-o", str(note), self.program, *args, "--json"]
        start = time.perf_counter()
        p = subprocess.run(cmd, env=env, stdin=subprocess.DEVNULL, capture_output=True, check=False)
        took = time.perf_counter() - start
        answer = json.loads(p.stdout or b"{}")
        why = None if p.returncode == 0 else str((answer.get("error") or {}).get("message"))[:120]
        row = {"step": step, "seconds": round(took, 2), "mb": int(note.read_text().split()[-1]) // 1024, "refused": why}
        self.log.append(row)
        print(f"{step:<28}{row['seconds']:>8.2f} s{row['mb']:>7} MB  {'REFUSED: ' + why if why else ''}", flush=True)
        return answer.get("result") or {}

    def elements(self, step):
        return [e["id"] for e in self.fid(step, "project", "list-elements").get("elements", [])]

    def run(self):
        fid = self.fid
        fid("create project", "project", "create-project", "--target", "root:work/first", "--label", "First", project=None)
        fid("import nominal", "import", "mesh-3mf", "--source", "root:in/nominal.3mf")
        nominal = self.elements("list, 1 mesh")[0]
        fid("import scan, 3MF", "import", "mesh-3mf", "--source", "root:in/scan.3mf")
        others = [e for e in self.elements("list, 2 meshes") if e != nominal]
        if not others:
            return
        scan = others[0]
        pair = ("--measured", scan, "--reference", nominal)
        near = fid("prealign", "align", "run-prealign", *pair)
        good = [c for c in near["candidates"] if c["score"] > 0.9]
        rank = min(good, key=lambda c: math.hypot(*c["transform"]["t"]))["rank"]
        start = fid("prealign, chosen", "align", "run-prealign", *pair, "--candidate-index", str(rank))["alignment"]
        fit = fid("best-fit", "align", "run-bestfit", *pair, "--parent", start, "--metric", "point_to_plane")
        fid("set active", "align", "set-active", "--alignment", fit["alignment"])
        how = ("--max-distance", "2mm", "--max-angle", "45deg", "--method", "normal")
        field = fid("compare", "compare", "surface-cad", "--actual", scan, "--nominal", nominal, *how)["outputs"][0]["element"]
        fid("bands", "compare", "surface-bin", "--field", field, "--bands", "-0.1mm,0.1mm", "--summary-only", "true")
        found = fid("extremes", "compare", "extreme-search", "--field", field, "--count", "1", "--separation", "5mm")
        fid("label the extreme", "compare", "point-add-labels-extremes", "--extremes", found["outputs"][0]["element"])
        places = []
        for name, x, y in (("Top", "15mm", "15mm"), ("Bump", "40mm", "25mm")):
            at = ("--position", x, "--position", y, "--position", "20mm")
            out = ("--direction", "0", "--direction", "0", "--direction", "1")
            limits = ("--search-radius", "6mm", "--lower", "-0.1mm", "--upper", "0.1mm", "--name", name)
            places += fid("make a place", "compare", "point-create", "--nominal", nominal, *at, *out, *limits)["outputs"]
        both = ("--points", places[0], "--points", places[1])
        fid("evaluate 2 places", "compare", "point-evaluate", *both, "--actual", scan)
        fid("label a place", "compare", "point-add-label", "--source", places[1])
        fid("evaluate 1 place again", "compare", "point-evaluate", "--points", places[0], "--actual", scan)
        fid("colour map", "view", "set-colormap", "--field", field, "--spec", json.dumps(COLOURS))
        size = ("--height", "720", "--width", "1280", "--view", "fit:isometric")
        fid("picture 1280x720", "capture", "take-screenshot", *size, "--field", field)
        made = fid("make a report", "report", "apply-template", "--template", "tmpl:deviation-summary", "--title", "First")
        for kind in ("pdf", "html"):
            to = ("--root", "root:work", "--name", f"first.{kind}")
            fid(f"export {kind}", "report", f"export-{kind}", "--resolved", made["report_id"], *to)
        self.elements("list at the end")
        fid("list, results checked", "project", "list-elements", "--check-scan-results", "true")
        fid("undo", "journal", "undo")
        fid("redo", "journal", "redo")
        fid("verify chain", "journal", "verify-chain")
        fid("(second) create", "project", "create-project", "--target", "root:work/second", "--label", "2", project=None)
        stl = ("--source", "root:in/scan.stl", "--unit", "mm")
        fid("(second) import scan, STL", "import", "mesh-stl", *stl, project="root:work/second")


def main(args):
    if len(args) == 3 and args[0] == "files":
        print("{} points, {} triangles".format(*files(Path(args[1]), float(args[2]))))
        return 0
    if len(args) == 4 and args[0] == "walk":
        base = Path(args[3]).resolve()
        base.mkdir(parents=True)
        points, triangles = files(base / "in", float(args[2]))
        print(f"{points} points, {triangles} triangles", flush=True)
        walk = Walk(str(Path(args[1]).resolve()), base)
        try:
            walk.run()
        finally:
            times = {"points": points, "triangles": triangles, "steps": walk.log}
            (base / "times.json").write_text(json.dumps(times, indent=1), encoding="utf-8")
        return 1 if any(r["refused"] for r in walk.log) else 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
