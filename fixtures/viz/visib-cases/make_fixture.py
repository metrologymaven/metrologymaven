#!/usr/bin/env python3
"""Independent reference for VIZ.VIEW.VISIB.MODEL AC-1 (project-authored, CC0).

Writes cases.json: the 16 entities of `scene-doc-small` (IDs, kinds, statuses and bounds from its
doc.txt; the names and tags are given here), and 40 cases of explicit rules, filters and layers
with the entities that are visible.

The rules, restated from the leaf: the first of these that applies to an entity decides. Its
explicit rule. The last-added filter that says something about it: "show" and "hide" speak about
the entities they match, "only" about every entity. The layers that hold it, which hide it if one
of them is hidden. Otherwise it is visible.

Nothing here runs the Rust code. Queries are built as Python values, written as text for the
product to read, and evaluated here from the values. Names are matched by a recursive matcher.

Run:  python fixtures/viz/visib-cases/make_fixture.py [--check]
"""

import json
import random
import sys
from functools import lru_cache
from pathlib import Path

HERE = Path(__file__).resolve().parent
NAMES = ["Bracket", "Body mesh", "Scan top", "Scan base", "Bore D1", "Bore D2", "Flatness A", "Position B",
         "Profile, all over", "Bore \"special\"", "Größe 7", "Bore D10", "Datum A", "Datum B", "Runout", "bore d1"]
TAGS = [[], ["cad"], ["scan"], ["scan", "base"], ["bore"], ["bore"], ["form"], ["position"], ["form"], ["bore", "key"],
        [], ["bore"], ["datum"], ["datum", "key"], [], []]


def entities():
    out = []
    lines = (HERE.parent / "scene-doc-small" / "doc.txt").read_text().splitlines()
    for line, name, tags in zip(lines, NAMES, TAGS, strict=True):
        part = line.split()
        status = part[3].split(":")[1].split("(")[0] if part[3].startswith("kernel:") else part[3]
        box = [float(v) for v in part[8:14]]
        out.append({"id": part[0], "kind": part[1], "name": name, "status": status, "tags": tags,
                    "bounds": [box[:3], box[3:]]})
    return out


def glob(pattern, name):
    @lru_cache(None)
    def at(i, j):
        if i == len(pattern):
            return j == len(name)
        if pattern[i] == "*":
            return at(i + 1, j) or (j < len(name) and at(i, j + 1))
        return j < len(name) and pattern[i] in ("?", name[j]) and at(i + 1, j + 1)

    return at(0, 0)


def holds(query, e):
    def one(field, values):
        if field == "type":
            return any(e["kind"] == v or e["kind"].startswith(v + ".") for v in values)
        if field == "status":
            return e["status"] in values
        if field == "tag":
            return any(t in values for t in e["tags"])
        if field == "name":
            return any(glob(v, e["name"]) for v in values)
        if field == "id":
            return e["id"] in values
        lo, hi = values[:3], values[3:]
        return all(lo[k] <= e["bounds"][0][k] and e["bounds"][1][k] <= hi[k] for k in range(3))

    return all(one(f, v) for f, v in query.items())


def text(query):
    def value(v):
        plain = v and v != "and" and not any(c.isspace() or c in '=,"\\' for c in v)
        return v if plain else '"' + v.replace("\\", "\\\\").replace('"', '\\"') + '"'

    def one(field, values):
        if field == "within":
            return "within = " + " ".join(repr(v) for v in values)
        return f"{field} = " + ", ".join(value(v) for v in values)

    return " and ".join(one(f, v) for f, v in query.items())


def visible(doc, case):
    out = []
    for e in doc:
        shown = True
        if e["id"] in case["rules"]:
            shown = case["rules"][e["id"]]
        else:
            for q, action in reversed(case["filters"]):
                hit = holds(q, e)
                if action == "only" or hit:
                    shown = hit if action == "only" else action == "show"
                    break
            else:
                for members, on in case["layers"]:
                    inside = e["id"] in members if isinstance(members, list) else holds(members, e)
                    if inside and not on:
                        shown = False
        if shown:
            out.append(e["id"])
    return sorted(out)


def cases(doc):
    ids = [e["id"] for e in doc]
    rule = lambda *pairs: {ids[i]: on for i, on in pairs}
    # (name, stale entities, rules, filters, layers)
    out = [
        ("nothing set", [], {}, [], []),
        ("one hidden", [], rule((1, False)), [], []),
        ("shown over a hidden layer", [], rule((4, True)), [], [({"tag": ["bore"]}, False)]),
        ("hidden over a show filter", [], rule((4, False)), [({"tag": ["bore"]}, "show")], []),
        ("hide nonconforming, one of them stale", [4], {}, [({"status": ["NONCONFORMS"]}, "hide")], []),
        ("hide stale", [4], {}, [({"status": ["stale"]}, "hide")], []),
        ("only nonconforming", [], {}, [({"status": ["NONCONFORMS"]}, "only")], []),
        ("the later filter decides", [], {}, [({"tag": ["bore"]}, "hide"), ({"name": ["Bore D1*"]}, "show")], []),
        ("the earlier filter does not", [], {}, [({"name": ["Bore D1*"]}, "show"), ({"tag": ["bore"]}, "hide")], []),
        ("only after hide", [], {}, [({"tag": ["key"]}, "hide"), ({"type": ["characteristic"]}, "only")], []),
        ("two layers, one hidden", [], {}, [], [({"tag": ["bore"]}, True), ({"tag": ["key"]}, False)]),
        ("a layer by list", [], {}, [], [(ids[:4], False)]),
        ("a box", [], {}, [({"within": [-0.05, -0.04, -0.02, 0.0, 0.04, 0.04]}, "only")], []),
        ("quotes and commas", [], {}, [({"name": ['Bore "special"', "Profile, all over"]}, "only")], []),
        ("one character", [], {}, [({"name": ["Bore D?"]}, "hide")], []),
        ("letter case counts", [], {}, [({"name": ["bore*"]}, "only")], []),
        ("not ASCII", [], {}, [({"name": ["Gr??e *"]}, "hide")], []),
        ("two conditions", [], {}, [({"type": ["characteristic"], "status": ["CONFORMS", "INDETERMINATE"]}, "only")], []),
        ("a show filter over a hidden layer", [], {}, [({"tag": ["key"]}, "show")], [({"type": ["characteristic"]}, False)]),
        ("an unknown type", [], {}, [({"type": ["char"]}, "only")], []),
    ]
    rnd = random.Random(20261222)
    statuses = ["CONFORMS", "NONCONFORMS", "INDETERMINATE", "NOT_DECIDABLE", "not_evaluated", "stale"]

    def query():
        pool = {
            "type": lambda: rnd.sample(["part", "mesh", "point_set", "characteristic"], rnd.randint(1, 2)),
            "status": lambda: rnd.sample(statuses, rnd.randint(1, 3)),
            "tag": lambda: rnd.sample(["cad", "scan", "bore", "form", "datum", "key"], rnd.randint(1, 3)),
            "name": lambda: rnd.sample(["*", "Bore*", "*a*", "?o*", "*D1*", "Datum ?", "*e*e*"], rnd.randint(1, 2)),
            "id": lambda: rnd.sample(ids, rnd.randint(1, 5)),
            "within": lambda: [-0.05, -0.04, -0.02, rnd.choice([0.0, 0.03, 0.07]), 0.04, rnd.choice([0.0, 0.04])],
        }
        return {f: pool[f]() for f in rnd.sample(sorted(pool), rnd.choice([1, 1, 2]))}

    for n in range(20):
        rules = {i: rnd.random() < 0.5 for i in rnd.sample(ids, rnd.randint(0, 4))}
        filters = [(query(), rnd.choice(["show", "hide", "hide", "only"])) for _ in range(rnd.randint(0, 3))]
        layers = [(query() if rnd.random() < 0.6 else sorted(rnd.sample(ids, 4)), rnd.random() < 0.4)
                  for _ in range(rnd.randint(0, 3))]
        stale = sorted(rnd.sample(range(16), 2))
        out.append((f"mixed {n + 1}", stale, rules, filters, layers))
    return out


def build():
    doc = entities()
    rows = []
    for name, stale, rules, filters, layers in cases(doc):
        seen = [dict(e, status="stale") if i in stale else e for i, e in enumerate(doc)]
        case = {"rules": rules, "filters": filters, "layers": layers}
        rows.append({
            "name": name,
            "stale": [doc[i]["id"] for i in stale],
            "visibility": [{"entity": i, "visible": on} for i, on in sorted(rules.items())],
            "filters": [{"id": n + 1, "query": text(q), "action": a} for n, (q, a) in enumerate(filters)],
            "layers": [dict({"entities": m} if isinstance(m, list) else {"query": text(m)},
                            id=n + 1, name=f"Layer {n + 1}", visible=on) for n, (m, on) in enumerate(layers)],
            "visible": visible(seen, case),
        })
    assert len(rows) == 40
    return json.dumps({"entities": doc, "cases": rows}, indent=1, ensure_ascii=False) + "\n"


if __name__ == "__main__":
    path = HERE / "cases.json"
    if "--check" in sys.argv:
        sys.exit(0 if path.read_text(encoding="utf-8") == build() else "cases.json differs")
    path.write_text(build(), encoding="utf-8")
