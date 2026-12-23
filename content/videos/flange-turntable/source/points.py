#!/usr/bin/env python3
"""Reads the distance of every scan point out of the recorded result, for check.py.

    python3 points.py FID PROJECT FIELD > points.json

`fid compare surface-bin` puts the points of the recorded field into bands. With bands of 0.1
micrometre the band of a point is its distance. Nothing is written to the project.
"""
import json
import subprocess
import sys

LOWEST_M, STEP_M, EDGES = -0.00014, 1e-7, 3400


def main(fid, project, field):
    edges = [round(LOWEST_M + i * STEP_M, 10) for i in range(EDGES)]
    run = subprocess.run([fid, "compare", "surface-bin", "--project", project, "--json", "--params", "-"],
                         input=json.dumps({"field": field, "bands": edges}), capture_output=True, text=True, check=False)
    answer = json.loads(run.stdout)
    if answer["outcome"] != "computed":
        sys.exit(run.stdout)
    json.dump({"field": field, "lowest_m": LOWEST_M, "step_m": STEP_M, "edges": EDGES,
               "band_set_digest": answer["result"]["band_set_digest"], "bins": answer["result"]["bins"]},
              sys.stdout, separators=(",", ":"))


if __name__ == "__main__":
    main(*sys.argv[1:])
