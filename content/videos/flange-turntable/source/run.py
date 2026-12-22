#!/usr/bin/env python3
"""Runs the inspection of video 1 with the real `fid` program, one process per command.

    python3 run.py --fid FID --project root:work/flange --part root:part --log commands.jsonl
                   [--frames 240 --width 1920 --height 1080 --supersample 2]

The roots `work` (export) and `part` (import, holding nominal.3mf and scan.3mf) must be in the
machine settings (`bus.fs_roots`), and the project folder must exist (`new_project`).
Every command, its parameters and its whole answer go to the log. Nothing here computes a result.
"""
import argparse
import json
import subprocess
import sys
import time


# The ground that every picture of a colour map has, in the app too: no colour of the map is like it.
BACKGROUND = "solid:#c8c8c8"


def main():
    p = argparse.ArgumentParser()
    for name in ["fid", "project", "part", "log"]:
        p.add_argument("--" + name, required=True)
    for name, value in [("frames", 240), ("width", 1920), ("height", 1080), ("supersample", 2)]:
        p.add_argument("--" + name, type=int, default=value)
    a = p.parse_args()
    log = open(a.log, "w", encoding="utf-8")

    def fid(group, command, params):
        began = time.time()
        run = subprocess.run([a.fid, group, command, "--project", a.project, "--json", "--params", "-"],
                             input=json.dumps(params), capture_output=True, text=True)
        if not run.stdout.strip():
            sys.exit(f"{group} {command}: exit {run.returncode}: {run.stderr}")
        answer = json.loads(run.stdout)
        log.write(json.dumps({"command": f"fid {group} {command}", "params": params, "answer": answer}) + "\n")
        log.flush()
        print(f"{group} {command}: {answer['outcome']} in {time.time() - began:.1f} s", flush=True)
        if answer["outcome"] not in ("committed", "computed"):
            sys.exit(json.dumps(answer, indent=1))
        return answer["result"]

    def mesh(name):
        fid("import", "mesh-3mf", {"source": f"{a.part}/{name}.3mf"})
        listed = fid("project", "list-elements", {})["elements"]
        new = [e["id"] for e in listed if e["type"] == "geo.mesh" and e["id"] not in seen]
        seen.update(new)
        return new[0]

    seen = set()

    nominal, scan = mesh("nominal"), mesh("scan")

    # All points, starting from where the scan is. The planted errors stay in and pull a little.
    aligned = fid("align", "run-bestfit", {"measured": scan, "reference": nominal, "metric": "point_to_plane"})
    if aligned["status"] != "ok":
        sys.exit(f"alignment: {aligned['status']}")
    compared = fid("compare", "surface-cad", {
        "actual": scan, "nominal": nominal, "alignment": aligned["alignment"], "method": "shortest",
        "max_distance": 0.001, "max_angle": 0.7853981633974483})
    field = compared["outputs"][0]["element"]
    fid("view", "set-colormap", {"field": field, "spec": {
        "mode": "stepped", "display_unit": "mm", "out_of_range": "clamp_hatch",
        "edges_m": ["-0.00015", "-0.0001", "-0.00005", "-0.00002", "0.00002", "0.00005", "0.0001", "0.00015"],
        "palette": {"id": "pal.step.cvd", "version": 1}}})
    request = {"turntable": True, "axis": "0,0,0.02:0,0,1", "angle": "360", "frames": a.frames,
               "start_view": "fit:isometric", "width": a.width, "height": a.height,
               "supersample": a.supersample, "field": field, "legend": True, "background": BACKGROUND}
    shown = fid("capture", "render-animation", request)
    print(json.dumps({"nominal": nominal, "scan": scan, "field": field, "report": compared["report"],
                      "transform": aligned["transform"], **shown}, indent=1))


if __name__ == "__main__":
    main()
