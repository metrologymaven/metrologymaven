"""Build the project scripts used by the GEO command acceptance tests. CC-BY-4.0."""
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent


def write(path, value):
    dest = ROOT / path
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_text(json.dumps(value, indent=1) + "\n", encoding="utf-8")


def combine(paths):
    # Join disjoint shells. Give entities distinct import labels and remap
    # references into the single arena in the same order as the source scripts.
    parts = ["vertices", "edges", "coedges", "loops", "faces", "shells"]
    out = {key: [] for key in parts}
    out.update(body_id="00112233445566778899aabbccddee21", license="CC-BY-4.0")
    for prefix, src in paths:
        start = {key: len(out[key]) for key in parts}
        for key in parts:
            for item in src[key]:
                if item.get("label"):
                    item["label"] = prefix + item["label"]
                if key == "edges":
                    item["start"] += start["vertices"]
                    item["end"] += start["vertices"]
                if key == "coedges":
                    item["edge"] += start["edges"]
                for field in ("coedges", "loops", "faces"):
                    if field in item:
                        item[field] = [i + start[field] for i in item[field]]
                out[key].append(item)
    return out


def read(path):
    return json.loads((ROOT / path).read_text(encoding="utf-8"))


if __name__ == "__main__":
    for name, src in [("cube", "cube_labelled"), ("defects", "defects/open_loop")]:
        write(f"topo/proj_{name}/project.json", {"body": src, "license": "CC-BY-4.0"})
    write("bracket_groups/project.json", {
        "body": "00112233-4455-6677-8899-aabbccddeeff",
        "faces": [f"f{i}" for i in range(1, 25)],
        "layers": {"L1": ["f1", "f2"], "L2": ["f3"]},
        "license": "CC-BY-4.0"
    })
    write("nominal/proj_block/body.json", combine([
        ("", read("nominal/split_faces.json")),
        ("", read("nominal/freeform.json")),
        ("block.", read("nominal/analytic_block.json")),
    ]))
