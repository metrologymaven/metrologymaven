#!/usr/bin/env python3
"""The way of a customer with real parts, through the `fid` program: see README.md in this folder."""

import argparse
import hashlib
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

# File of the NIST collection (README.md says where it comes from) and its SHA-256.
PARTS = {
    "ctc_01": ("nist_ctc_01_asme1_ap242-e1.stp", "85a5752da05f53c456ca3a9e038c90358e1d5a3141d1f0d6e5f0970f2356e821"),
    "ctc_02": ("nist_ctc_02_asme1_ap242-e2.stp", "99a0a2079ddeb64d05c2432cbe931fa17c89da60d8b0bcb0b11bd0ed94fa2e68"),
    "ftc_08": ("nist_ftc_08_asme1_ap242-e2.stp", "7b9283b4288d152fd181d76c39285d7c79fbba34fda1e14a41ac4a983f6d68b3"),
    "stc_09": ("nist_stc_09_asme1_ap242-e3.stp", "737423afcb223b87d92a4ea7646a97d8d55fb21cc24ba2fb72b952336bcf1fad"),
    "stc_10": ("nist_stc_10_asme1_ap242-e2.stp", "fba4f46cab1ce1402362038036884631b4a41afe1c9efc5681d358c39db7ed5f"),
}
# Heights in mm of the places that differ from the design, on flat places.
HEIGHTS = [-0.5, 0.4, -0.3, 0.2, -0.1, 0.05]
# Radius of a place in mm, and whether each lies on another face. A thin part has few faces that are large.
SEARCHES = [(8.0, True), (8.0, False), (4.0, False), (2.0, False)]
APART = 16.0  # mm
TRIES = 600  # places looked at for each radius
OFF_SURFACE = 0.3  # mm: how far the loose points lie off the surface at most
POINTS = 5000
# What is still right, in mm. A STEP file has edges some um off their own faces, and a triangle leaves a curved
# surface by up to 5 um.
SAME_MEAN, SAME_LIMIT, ELSEWHERE = 1e-4, 1e-3, 0.02


# ---- The scans, and the reference: Open CASCADE, which shares no code with the program.


def shape_of(path):
    from OCP.STEPControl import STEPControl_Reader

    reader = STEPControl_Reader()
    reader.ReadFile(str(path))
    reader.TransferRoots()
    return reader.OneShape()


def solid_of(shape):
    """The solid with the most faces: files have single surfaces beside the part."""
    from OCP.TopAbs import TopAbs_FACE, TopAbs_SOLID
    from OCP.TopExp import TopExp_Explorer

    found, e = [], TopExp_Explorer(shape, TopAbs_SOLID)
    while e.More():
        n, f = 0, TopExp_Explorer(e.Current(), TopAbs_FACE)
        while f.More():
            n += 1
            f.Next()
        found.append((n, e.Current()))
        e.Next()
    return max(found, key=lambda x: x[0])[1]


def triangles_of(solid):
    """The surface as triangles in mm, with vertices about 1/250 of the part apart, and no gaps."""
    import numpy as np
    from OCP.BRep import BRep_Tool
    from OCP.BRepMesh import BRepMesh_IncrementalMesh
    from OCP.TopAbs import TopAbs_FACE, TopAbs_REVERSED
    from OCP.TopExp import TopExp_Explorer
    from OCP.TopLoc import TopLoc_Location
    from OCP.TopoDS import TopoDS

    BRepMesh_IncrementalMesh(solid, 0.005, False, 0.2, False)
    out, e = [], TopExp_Explorer(solid, TopAbs_FACE)
    while e.More():
        face = TopoDS.Face_s(e.Current()) if hasattr(TopoDS, "Face_s") else TopoDS.Face(e.Current())
        place = TopLoc_Location()
        mesh = BRep_Tool.Triangulation_s(face, place)
        if mesh is not None:
            move = place.Transformation()
            nodes = [mesh.Node(i).Transformed(move) for i in range(1, mesh.NbNodes() + 1)]
            p = np.array([[q.X(), q.Y(), q.Z()] for q in nodes])
            t = np.array([mesh.Triangle(i).Get() for i in range(1, mesh.NbTriangles() + 1)]).reshape(-1, 3) - 1
            out.append(p[t[:, ::-1] if e.Current().Orientation() == TopAbs_REVERSED else t])
        e.Next()
    tri = np.concatenate(out)
    step = max(math.sqrt(areas(tri)[1].sum() / 60000), 0.5)
    # An edge that is too long is divided in the middle, seen from both of its triangles.
    for _ in range(14):
        length = np.linalg.norm(tri - np.roll(tri, -1, 1), axis=2)
        k, long = length.argmax(1), length.max(1) > 2 * step
        if not long.any():
            break
        a, kk, m = tri[long], k[long], np.arange(long.sum())
        p, q, o = a[m, kk], a[m, (kk + 1) % 3], a[m, (kk + 2) % 3]
        mid = (p + q) / 2
        tri = np.concatenate([tri[~long], np.stack([p, mid, o], 1), np.stack([mid, q, o], 1)])
    return tri


def areas(tri):
    import numpy as np

    n = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
    size = np.linalg.norm(n, axis=1)
    return n / np.maximum(size, 1e-30)[:, None], size / 2


def change(tri):
    """Dents and bumps of known height on flat places. Returns the triangles and `[place, height]`."""
    import numpy as np

    normal, area = areas(tri)
    middle = tri.mean(1)
    places, used, rng = [], set(), np.random.default_rng(7)
    for radius, other_face in SEARCHES:
        for i in rng.permutation(np.flatnonzero(area > 1e-9))[:TRIES]:
            if len(places) == len(HEIGHTS):
                break
            key = (*np.round(normal[i], 2), round(float(middle[i] @ normal[i]), 2))
            close = any(np.linalg.norm(middle[i] - p[0]) < 2 * APART for p in places)
            if close or (other_face and key in used):
                continue
            near = np.linalg.norm(middle - middle[i], axis=1) < radius
            flat = (np.abs(normal[near] @ normal[i] - 1) < 1e-6).all()
            if not flat or (np.abs((middle[near] - middle[i]) @ normal[i]) > 1e-3).any():
                continue
            # A hole or a rim within the place.
            if abs(area[near].sum() / (math.pi * radius**2) - 1) > 0.1:
                continue
            used.add(key)
            places.append((middle[i], normal[i].copy(), radius, HEIGHTS[len(places)]))
    points = tri.reshape(-1, 3)
    moved, made = points.copy(), []
    for at, n, radius, height in places:
        r = np.linalg.norm(points - at, axis=1)
        k = (r < radius) & (np.abs((points - at) @ n) < 1e-3)
        lift = height * np.cos(r[k] / radius * math.pi / 2) ** 2
        moved[k] += np.outer(lift, n)
        # The nearest point of the scan is not in the middle: what the scan holds is what must be found.
        if len(lift) and np.abs(lift).max() > 0.02:
            made.append([at.tolist(), float(lift[np.abs(lift).argmax()])])
    return moved.reshape(-1, 3, 3), made


def save_stl(path, tri):
    import numpy as np

    rows = np.zeros(len(tri), dtype=[("n", "<f4", 3), ("v", "<f4", (3, 3)), ("a", "<u2")])
    rows["v"] = tri
    path.write_bytes(b"scan made with Open CASCADE".ljust(80) + np.uint32(len(tri)).tobytes() + rows.tobytes())


def loose_points(tri):
    import numpy as np

    normal, area = areas(tri)
    rng = np.random.default_rng(5)
    i = rng.choice(len(tri), POINTS, p=area / area.sum())
    on = np.einsum("ij,ijk->ik", rng.dirichlet([1, 1, 1], POINTS), tri[i])
    return (on + normal[i] * rng.uniform(-OFF_SURFACE, OFF_SURFACE, POINTS)[:, None]).round(9)


def distances(solid, points):
    """The distance of every point from the surface of the solid, positive outside."""
    import numpy as np
    from OCP.BRep import BRep_Builder
    from OCP.BRepBuilderAPI import BRepBuilderAPI_MakeVertex
    from OCP.BRepClass3d import BRepClass3d_SolidClassifier
    from OCP.BRepExtrema import BRepExtrema_DistShapeShape
    from OCP.gp import gp_Pnt
    from OCP.TopAbs import TopAbs_IN, TopAbs_SHELL
    from OCP.TopExp import TopExp_Explorer
    from OCP.TopoDS import TopoDS_Compound

    build, shells, e = BRep_Builder(), TopoDS_Compound(), TopExp_Explorer(solid, TopAbs_SHELL)
    build.MakeCompound(shells)
    while e.More():
        build.Add(shells, e.Current())
        e.Next()
    side, out = BRepClass3d_SolidClassifier(solid), []
    for p in points:
        at = gp_Pnt(*map(float, p))
        d = BRepExtrema_DistShapeShape(BRepBuilderAPI_MakeVertex(at).Vertex(), shells).Value()
        side.Perform(at, 1e-9)
        out.append(-d if side.State() == TopAbs_IN else d)
    return np.array(out)


# ---- The program.


class Program:
    def __init__(self, binary, project):
        self.binary, self.project, self.steps = binary, project, []

    def run(self, *args):
        """Runs a command and returns its result; its time and memory go into the table."""
        env = {**os.environ, "FID_PROJECT": self.project}
        with tempfile.TemporaryFile() as out:
            begin, memory = time.monotonic(), 0
            child = subprocess.Popen([self.binary, *args, "--json"], stdout=out, env=env)
            # What the system reports at the end counts the memory of this script too.
            while not (ended := os.wait4(child.pid, os.WNOHANG))[0]:
                memory = max(memory, peak_kib(child.pid))
                time.sleep(0.02)
            _, status, used = ended
            child.returncode = os.waitstatus_to_exitcode(status)
            seconds = time.monotonic() - begin
            out.seek(0)
            text = out.read().decode()
        step = {
            "command": " ".join(args[:2]),
            "seconds": round(seconds, 1),
            "cpu_seconds": round(used.ru_utime + used.ru_stime, 1),
            "gigabytes": round(memory / 2**20, 2),
        }
        self.steps.append(step)
        print(f"    {step['command']}: {step['seconds']} s, {step['gigabytes']} GB", flush=True)
        answer = json.loads(text) if text.strip() else {}
        if child.returncode != 0:
            sys.exit(f"{' '.join(args)} failed: {json.dumps(answer.get('error'))}")
        return answer.get("result", {})


def peak_kib(pid):
    try:
        lines = Path(f"/proc/{pid}/status").read_text().splitlines()
    except OSError:
        return 0
    return next((int(x.split()[1]) for x in lines if x.startswith("VmHWM")), 0)


def compare(fid, actual, nominal, alignment="none"):
    return fid.run(
        *("compare", "surface-cad", "--actual", actual, "--nominal", nominal, "--alignment", alignment),
        *("--method", "shortest", "--max-distance", "1 mm", "--max-angle", "90 deg"),
    )


def walk(name, args, base):
    """One part from its file to its report. Returns a row of the table."""
    import numpy as np

    file, digest = PARTS[name]
    source = args.nist / file
    if hashlib.sha256(source.read_bytes()).hexdigest() != digest:
        sys.exit(f"{source} is not the file this table is about")
    print(f"{name}", flush=True)
    shutil.copyfile(source, base / "in" / f"{name}.stp")
    solid = solid_of(shape_of(source))
    clean = triangles_of(solid)
    scan, made = change(clean)
    save_stl(base / "in" / f"{name}.stl", scan)
    loose = loose_points(clean)
    np.savetxt(base / "in" / f"{name}.xyz", loose, fmt="%.9f", header="x y z", comments="")
    want = distances(solid, loose)

    fid, wrong = Program(args.fid, f"root:out/{name}"), []
    fid.run("project", "create-project", "--target", fid.project, "--label", name)
    parts = fid.run("import", "cad-step", "--source", f"root:in/{name}.stp")["created"]
    nominal = max(parts, key=lambda p: int(p.get("faces", 0)))["id"]
    actual = ("--unit", "mm", "--role", "actual")
    mesh = fid.run("import", "mesh-stl", "--source", f"root:in/{name}.stl", *actual)["created"][0]["id"]
    options = ("--options", '{"confirm_mapping":true}')
    cloud = fid.run("import", "cloud-ascii", "--source", f"root:in/{name}.xyz", *actual, *options)["created"][0]["id"]

    # Loose points: the program and Open CASCADE measure the same ones.
    got = compare(fid, cloud, nominal)["report"]
    theirs = {"mean": want.mean(), "min": want.min(), "max": want.max()}
    off = {k: abs(got[k] * 1e3 - v) for k, v in theirs.items()}
    if got["valid"] != POINTS:
        wrong.append(f"{POINTS - got['valid']} loose points have no deviation")
    elif off["mean"] > SAME_MEAN or max(off["min"], off["max"]) > SAME_LIMIT:
        wrong.append(f"loose points: {got} and {theirs}")

    # The scan: every place that was changed is found, and nothing else.
    done = compare(fid, mesh, nominal)
    field, scan_report = done["outputs"][0]["element"], done["report"]
    find = ("--count", str(len(HEIGHTS) + 4), "--separation", f"{APART / 2} mm")
    extremes = fid.run("compare", "extreme-search", "--field", field, *find)
    seen = list(places_in(extremes))
    found = []
    for at, height in made:
        here = [v for p, v in seen if math.dist(p, at) < APART / 2 and v * height > 0]
        found.append(max(here, key=abs, default=None))
        if found[-1] is None or abs(found[-1] - height) > 0.02:
            wrong.append(f"the change of {height:+.3f} mm at {at} was read as {found[-1]}")
    rest = [v for p, v in seen if all(math.dist(p, at) >= APART / 2 for at, _ in made)]
    elsewhere = max(map(abs, rest), default=0.0)
    if elsewhere > ELSEWHERE:
        wrong.append(f"a deviation of {elsewhere:.4f} mm where the scan was not changed")

    # The report, as files.
    template = ("--template", "tmpl:deviation-summary", "--title", name)
    report = fid.run("report", "apply-template", *template)["report_id"]
    fid.run("report", "generate-report", "--report", report)
    fid.run("report", "export-pdf", "--resolved", report, "--root", "root:out", "--name", f"{name}.pdf")
    fid.run("report", "export-html", "--resolved", report, "--root", "root:out", "--name", f"{name}.html")
    for end in ("pdf", "html"):
        if not (base / "out" / f"{name}.{end}").is_file():
            wrong.append(f"there is no {name}.{end}")
    page = (base / "out" / f"{name}.html").read_text()
    for limit in ("min", "max"):
        if f"{scan_report[limit] * 1e3:.4f}" not in page:
            wrong.append(f"the report does not have the deviation of {scan_report[limit] * 1e3:.4f} mm")

    if args.bestfit:
        turned = scan @ turn().T + np.array([1.5, -0.8, 0.6])
        save_stl(base / "in" / f"{name}_moved.stl", turned)
        moved = fid.run("import", "mesh-stl", "--source", f"root:in/{name}_moved.stl", *actual)["created"][0]["id"]
        fit = ("--measured", moved, "--reference", nominal, "--metric", "point_to_plane")
        aligned = fid.run("align", "run-bestfit", *fit)
        after = compare(fid, moved, nominal, aligned["alignment"])["report"]
        if abs(after["min"] - scan_report["min"]) > 5e-6 or abs(after["max"] - scan_report["max"]) > 5e-6:
            wrong.append(f"after the best fit: {after}, and in place: {scan_report}")

    # A part takes some hundred MB. What went wrong can be looked at afterwards.
    if wrong or args.keep:
        print(f"    kept: {base / 'out' / name} and its files in {base / 'in'}", flush=True)
    else:
        for kind in (".stp", ".stl", ".xyz", "_moved.stl"):
            (base / "in" / f"{name}{kind}").unlink(missing_ok=True)
        shutil.rmtree(base / "out" / name)
    return {
        "part": name,
        "triangles": len(scan),
        "points": scan_report["valid"] + scan_report["no_match"],
        "no_match": scan_report["no_match"],
        "not_judged": scan_report.get("not_judged"),
        "difference_um": {k: round(v * 1e3, 4) for k, v in off.items()},
        "made_mm": [round(h, 4) for _, h in made],
        "found_mm": [None if v is None else round(v, 4) for v in found],
        "elsewhere_mm": round(elsewhere, 4),
        "steps": fid.steps,
        "wrong": wrong,
    }


def turn():
    """3 degrees about z after -2 degrees about x."""
    import numpy as np

    a, b = math.radians(3), math.radians(-2)
    z = np.array([[math.cos(a), -math.sin(a), 0], [math.sin(a), math.cos(a), 0], [0, 0, 1]])
    return z @ np.array([[1, 0, 0], [0, math.cos(b), -math.sin(b)], [0, math.sin(b), math.cos(b)]])


def places_in(value):
    """Every `(place, value)` in mm of an answer of `extreme-search`."""
    if isinstance(value, dict):
        at = value.get("position") or value.get("place") or value.get("point")
        if isinstance(at, list) and len(at) == 3 and isinstance(value.get("value"), (int, float)):
            yield [x * 1e3 for x in at], value["value"] * 1e3
            return
        value = list(value.values())
    if isinstance(value, list):
        for v in value:
            yield from places_in(v)


def table(rows):
    def cost(row, command):
        s = next((s for s in row["steps"] if s["command"] == command), None)
        return f"{s['seconds']} s, {s['gigabytes']} GB" if s else "-"

    out = [
        (
            "| Part | Triangles | Points | No match | STEP import | Scan import | Comparison | Report | Largest difference "
            "from Open CASCADE | Changes found | Elsewhere at most |"
        ),
        "|---|---|---|---|---|---|---|---|---|---|---|",
    ]
    for r in rows:
        # The first comparison is that of the loose points.
        scans = [s for s in r["steps"] if s["command"] == "compare surface-cad"][1:2]
        shown = {**r, "steps": [s for s in r["steps"] if s["command"] != "compare surface-cad"] + scans}
        right = sum(1 for m, f in zip(r["made_mm"], r["found_mm"]) if f is not None and abs(m - f) <= 0.02)
        cells = [
            *(r["part"], f"{r['triangles']:,}", f"{r['points']:,}", r["no_match"]),
            *(cost(shown, c) for c in ("import cad-step", "import mesh-stl", "compare surface-cad")),
            cost(shown, "report generate-report"),
            f"{max(r['difference_um'].values())} um",
            f"{right} of {len(r['made_mm'])}",
            f"{r['elsewhere_mm']} mm",
        ]
        out.append("| " + " | ".join(map(str, cells)) + " |")
    return "\n".join(out)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--fid", type=Path, required=True, help="the program, built with --release")
    p.add_argument("--nist", type=Path, required=True, help="the folder with the STEP files of NIST")
    p.add_argument("--work", type=Path, required=True, help="a new folder for the projects and the results")
    p.add_argument("--parts", nargs="+", choices=PARTS, default=list(PARTS))
    p.add_argument("--bestfit", action="store_true", help="also turn the scan away and fit it back (slow)")
    p.add_argument("--keep", action="store_true", help="keep the projects and the scans of parts without a fault, too")
    p.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)
    args = p.parse_args()
    args.fid, args.nist, base = args.fid.resolve(strict=True), args.nist.resolve(strict=True), args.work.resolve()
    if not args.inside:
        for folder in ("in", "out", "home", "etc/fiducial"):
            (base / folder).mkdir(parents=True)
        roots = [("in", "import", "in"), ("out", "export", "out")]
        roots = [{"id": i, "kind": k, "path": str(base / d)} for i, k, d in roots]
        settings = {"format": "fid-settings/1", "values": {"bus.fs_roots": roots}}
        (base / "etc/fiducial/settings.json").write_text(json.dumps(settings))
        # The folders that the program may use are in /etc, so the run sees an /etc of its own.
        alone = ["unshare", "-r", "-m", "--propagation", "private", "--", sys.executable, "-I", __file__, "--inside"]
        sys.exit(subprocess.run([*alone, *sys.argv[1:]], check=False).returncode)
    subprocess.run(["mount", "--bind", str(base / "etc"), "/etc"], check=True)
    os.environ["HOME"] = str(base / "home")
    rows = []
    for name in args.parts:
        rows.append(walk(name, args, base))
        (base / "results.json").write_text(json.dumps(rows, indent=1) + "\n")
    print("\n" + table(rows))
    faults = [f"{r['part']}: {w}" for r in rows for w in r["wrong"]]
    print("\n".join(faults) or "\nEverything was found.")
    sys.exit(1 if faults else 0)


if __name__ == "__main__":
    main()
