#!/usr/bin/env python3
"""Writes one_bad_face.json (GEO.CAD.TESS.BODY AC-3) from the cube of the analytic set: the loop of its lowest
face crosses itself, over edges that no other face has. With --check it only compares."""
import json
import math
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent


def one_bad_face():
    d = json.loads((HERE / "analytic_set" / "cube.json").read_text(encoding="utf-8"))
    d["description"] = "cube 20 mm whose face f-zlo has the loop v0 v2 v1 v3, which crosses itself (AC-3)"
    d["body_id"] = "0bad0bad0bad0bad0bad0bad0bad0bad"
    corner = [v["point"] for v in d["vertices"]]
    place = {e["label"]: i for i, e in enumerate(d["edges"])}

    def own(a, b, label):
        way = [corner[b][k] - corner[a][k] for k in range(3)]
        length = math.sqrt(sum(x * x for x in way))
        curve = {
            "type": "line",
            "origin": corner[a],
            "axis": [0.0, 0.0, 1.0],
            "ref_dir": [x / length for x in way],
        }
        d["edges"].append({"start": a, "end": b, "range": [0.0, length], "curve": curve, "label": label})
        return len(d["edges"]) - 1

    # e13 itself runs the other way in this loop than the builder allows beside its neighbour.
    loop = [(place["e02"], "same"), (own(2, 1, "x21"), "same"), (own(1, 3, "x13"), "same"), (own(3, 0, "x30"), "same")]
    for at, (edge, sense) in zip(d["loops"][0]["coedges"], loop):
        d["coedges"][at].update(edge=edge, sense=sense)
    d["shells"][0]["closed"] = False
    return json.dumps(d, indent=1) + "\n"


def main():
    path = HERE / "one_bad_face.json"
    text = one_bad_face()
    if "--check" not in sys.argv[1:]:
        path.write_text(text, encoding="utf-8", newline="\n")
    elif not path.exists() or path.read_text(encoding="utf-8") != text:
        sys.exit("make_body_fixtures: stale: one_bad_face.json (run without --check)")
    else:
        print("make_body_fixtures: ok")


if __name__ == "__main__":
    main()
