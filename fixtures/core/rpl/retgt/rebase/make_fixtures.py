#!/usr/bin/env python3
"""Generate the branches of CORE.RPL.RETGT.REBASE (AC-1, AC-2, AC-3, AC-5).

A project here is a map from element to number, with four commands:

  demo.add@1 {id, value}   makes an element; one that exists is `conflict`
  demo.set@1 {id, value}   changes one; one that does not exist is `precondition`
  demo.sum@1 {id, of}      makes an element with the sum of others; a missing one is `precondition`
  demo.drop@1 {id}         deletes one; one that does not exist is `precondition`

`common`, `main` and `agent` are the commands before the fork and on each side after it. `expected`
is worked out here, apart from the Rust code: for each step of the agent the value on both sides, or
the step that conflicts. The branches come from a generator with a fixed seed. Standard library only.

Usage: python fixtures/core/rpl/retgt/rebase/make_fixtures.py
"""

import json
import pathlib
import random

HERE = pathlib.Path(__file__).parent


def run(state, cmd):
    """The new value of the element (None if deleted), or the code of the error."""
    name, a = cmd["command"], cmd["args"]
    if name == "demo.add@1":
        if a["id"] in state:
            return "conflict", None
        value = a["value"]
    elif name == "demo.sum@1":
        if a["id"] in state:
            return "conflict", None
        if any(o not in state for o in a["of"]):
            return "precondition", None
        value = sum(state[o] for o in a["of"])
    elif a["id"] not in state:
        return "precondition", None
    elif name == "demo.drop@1":
        del state[a["id"]]
        return None, None
    else:
        value = a["value"]
    state[a["id"]] = value
    return None, value


def expect(case):
    base = {}
    for c in case["common"]:
        assert run(base, c)[0] is None, c
    source, target = dict(base), dict(base)
    for c in case["main"]:
        assert run(target, c)[0] is None, c
    before = [run(source, c) for c in case["agent"]]
    assert all(e is None for e, _ in before), case["name"]
    steps, conflict = [], None
    for i, c in enumerate(case["agent"]):
        error, value = run(target, c)
        if error:
            conflict = {"step": i + 1, "code": error}
            break
        steps.append({"before": before[i][1], "after": value,
                      "outcome": "IDENTICAL" if value == before[i][1] else "DIVERGENT"})
    case["expected"] = {"steps": steps, "conflict": conflict}
    return case


def add(i, v):
    return {"command": "demo.add@1", "args": {"id": i, "value": v}}


def put(i, v):
    return {"command": "demo.set@1", "args": {"id": i, "value": v}}


def total(i, of):
    return {"command": "demo.sum@1", "args": {"id": i, "of": of}}


def drop(i):
    return {"command": "demo.drop@1", "args": {"id": i}}


def main():
    rng = random.Random(20261222)
    n = lambda: rng.randrange(1, 1000)
    common = [add("a", n()), add("b", n()), add("c", n()), add("d", n())]
    agent = [put("a", n()), add("p", n()), total("q", ["a", "p"]), put("b", n()), put("q", n()), drop("b")]
    cases = [
        {"name": "diverged", "common": common, "main": [put("c", n()), add("m", n()), drop("d")], "agent": agent},
        {"name": "conflict", "common": common, "main": [put("d", n()), drop("c")],
         "agent": [put("a", n()), add("p", n()), put("c", n()), put("b", n())]},
        {"name": "changed", "common": common, "main": [put("c", n())],
         "agent": [put("a", n()), total("q", ["a", "c"]), put("b", n())]},
        {"name": "same_id", "common": common, "main": [add("p", 7)], "agent": [put("a", n()), add("p", 7)]},
        {"name": "forward", "common": common, "main": [], "agent": agent},
    ]
    for case in cases:
        out = json.dumps(expect(case), indent=1) + "\n"
        (HERE / f"{case['name']}.json").write_text(out, encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
