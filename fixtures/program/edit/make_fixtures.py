#!/usr/bin/env python3
"""Fixtures of spec node AUTO.PROG.EDIT (step edits, structural edits, editor views).

Writes two canonical Command Programs (AUTO.PROG.FMT) over the demo commands of
fixtures/manifest/prog-demo.json and their expected editor views. `base` has every kind of nesting,
an operator step and a subroutine; `macro` is a flat recording of nine steps. The command view is
built here from the program by the rules of spec/auto/prog/edit/views/NODE.md, apart from the Rust
code; the blocks of the summary view are written by hand.

Stdlib only. CC-BY-4.0 project data. `--check` fails if a committed file differs.
"""

import json
import sys
import uuid
from pathlib import Path

HERE = Path(__file__).resolve().parent


def canon(v):
    """RFC 8785 for this data: ASCII keys, integers only."""
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def sid(group, n):
    return f"0190d000-0000-7000-8000-{group:04x}{n:08x}"


def step(group, n, kind, **fields):
    return {"step_id": sid(group, n), "kind": kind, **fields}


def lit(v):
    return {"literal": v}


def ex(v):
    return {"expr": v}


def program(group, main, title, variables=(), subroutines=()):
    return {"format": "fid-program", "format_version": 1, "program_id": sid(group, 0), "meta": {"title": title},
            "params": [], "variables": list(variables), "subroutines": list(subroutines), "main": main}


def offset(group, n, axis, note, value):
    args = {"axis": lit(axis), "note": lit(note), "offset": value}
    return step(group, n, "invoke", command="demo.set_offset", major=2, args=args)


def measure(group, n, feature, samples, **bind):
    args = {"feature": lit(feature), "samples": samples}
    return step(group, n, "invoke", command="demo.measure", major=1, args=args, **bind)


def touch(group, n, index, bind):
    args = {"approach": lit("slow"), "index": index}
    return step(group, n, "invoke", command="probe.touch_point", major=2, args=args, bind=bind)


# ------------------------------------------------------------ the programs

B = 17
BASE = program(B, [
    step(B, 1, "comment", text="Touch the part three times"),
    step(B, 2, "assign", var="total", expr="0"),
    step(B, 3, "loop", mode="counted", var="i", to="3", step="1", max_iterations=3, **{"from": "1"}, body=[
        touch(B, 4, ex("i"), "p"),
        step(B, 5, "if", branches=[{"cond": "p.deviation > 0.5[mm]", "body": [
            offset(B, 6, "x", "over", ex("p.deviation")),
        ]}], else_body=[step(B, 7, "assign", var="total", expr="total + 1")]),
    ]),
    step(B, 8, "operator", descriptor={"format": "operator-v1", "prompt": "Turn the part.", "fields": []}),
    step(B, 9, "call", subroutine="fix", args={"n": ex("total")}),
    measure(B, 10, "bore", ex("total + 1")),
], "Edit base", variables=[{"name": "total", "type": "int"}], subroutines=[{
    "name": "fix", "params": [{"name": "n", "type": "int"}], "body": [
        offset(B, 11, "z", "fix", lit({"unit": "mm", "value": "1"})),
        step(B, 12, "return"),
    ]}])

M = 18
ELEMENTS = ["0190d000-0000-7000-8000-0000000000e1", "0190d000-0000-7000-8000-0000000000e2"]


def cylinder(n, element):
    args = {"max_iter": lit(5), "points": lit(element), "tol": lit({"unit": "mm", "value": "0.01"})}
    return step(M, n, "invoke", command="feature.fit_cylinder", major=1, args=args)


MACRO = program(M, [
    step(M, 1, "comment", text="## Set up"),
    step(M, 2, "invoke", command="demo.read_status", major=1, args={}, bind="frame"),
    measure(M, 3, "bore", ex("if frame.ready then 4 else 2"), bind="a"),
    touch(M, 4, lit(1), "d"),
    offset(M, 5, "x", "five", ex("a.deviation")),
    measure(M, 6, "slot", ex("if frame.ready then 3 else 1")),
    offset(M, 7, "y", "seven", ex("d.deviation")),
    cylinder(8, ELEMENTS[0]),
    cylinder(9, ELEMENTS[1]),
], "A recorded macro")
# Both elements were there before the recording, so the program must say that every run shares them.
MACRO["meta"]["shared_elements"] = ELEMENTS

# ------------------------------------------------------------ the command view

TITLES = {
    "assign": "Set variable", "if": "If", "call": "Call subroutine", "return": "Return",
    "operator": "Ask operator", "comment": "Comment", "loop": "Repeat a number of times",
}


def rows(doc):
    out = []

    def args(s):
        k = s["kind"]
        named = lambda xs, prefix="": [{"name": prefix + n, **v} for n, v in sorted(xs.items())]  # noqa: E731
        if k == "invoke":
            return named(s["args"])
        if k == "call":
            return [{"name": "subroutine", "literal": s["subroutine"]}] + named(s["args"], "args.")
        if k == "assign":
            return [{"name": "var", "literal": s["var"]}, {"name": "expr", "expr": s["expr"]}]
        if k == "if":
            return [{"name": f"branch{i}.cond", "expr": b["cond"]} for i, b in enumerate(s["branches"])]
        if k == "loop":
            bounds = [{"name": n, "expr": s[n]} for n in ("from", "to", "step")]
            return ([{"name": "var", "literal": s["var"]}] + bounds
                    + [{"name": "max_iterations", "literal": s["max_iterations"]}])
        if k == "operator":
            return [{"name": "descriptor", "literal": s["descriptor"]}]
        if k == "comment":
            return [{"name": "text", "text": {"text": s["text"], "untrusted": True}}]
        return []

    def walk(steps, block, depth):
        for i, s in enumerate(steps):
            command = f"{s['command']}@{s['major']}" if s["kind"] == "invoke" else None
            out.append({
                "args": args(s), "at": f"{block}:{i}", "bind": s.get("bind"), "command": command, "depth": depth,
                "diagnostics": [], "kind": s["kind"], "provenance": None, "step_id": s["step_id"],
                "title": f"Fixture {command}" if command else TITLES[s["kind"]],
            })
            for n, b in enumerate(s.get("branches", [])):
                walk(b["body"], f"{s['step_id']}/branch{n}", depth + 1)
            walk(s.get("else_body", []), f"{s['step_id']}/else", depth + 1)
            walk(s.get("body", []), f"{s['step_id']}/body", depth + 1)

    walk(doc["main"], "main", 0)
    for sub in doc["subroutines"]:
        walk(sub["body"], f"sub/{sub['name']}", 0)
    return out


# ------------------------------------------------------------ the summary view


def blocks(group, table):
    """`table`: (name, kind, title, untrusted, step numbers, parent's place)."""
    space = uuid.uuid5(uuid.UUID(sid(group, 0)), "summary-view")
    ids = [str(uuid.uuid5(space, row[0])) for row in table]
    return [{
        "block_id": ids[i], "has_errors": False, "kind": kind, "parent": None if parent is None else ids[parent],
        "provenance": [], "step_ids": [sid(group, n) for n in steps], "title": {"text": title, "untrusted": untrusted},
    } for i, (_, kind, title, untrusted, steps, parent) in enumerate(table)]


BASE_BLOCKS = blocks(B, [
    (f"{sid(B, 1)}/commands", "commands", "Program steps", False, [1, 2], None),
    (f"{sid(B, 3)}/loop", "loop", "Repeat a number of times", False, [3], None),
    (f"{sid(B, 4)}/commands", "commands", "Fixture probe.touch_point@2", False, [4], 1),
    (f"{sid(B, 5)}/if", "if", "If", False, [5], 1),
    (f"{sid(B, 6)}/commands", "commands", "Fixture demo.set_offset@2", False, [6], 3),
    (f"{sid(B, 7)}/commands", "commands", "Program steps", False, [7], 3),
    (f"{sid(B, 8)}/operator", "operator", "Ask operator", False, [8], None),
    (f"{sid(B, 9)}/commands", "commands", "Fixture demo.measure@1", False, [9, 10], None),
    ("subroutine/0", "subroutine", "Subroutine 1", False, [], None),
    (f"{sid(B, 11)}/commands", "commands", "Fixture demo.set_offset@2", False, [11, 12], 8),
])
MACRO_BLOCKS = blocks(M, [
    (f"{sid(M, 1)}/section", "section", "Set up", True, [1, 2, 3], None),
    (f"{sid(M, 4)}/commands", "commands", "Fixture probe.touch_point@2", False, [4], None),
    (f"{sid(M, 5)}/commands", "commands", "Fixture demo.set_offset@2 (2 times), Fixture demo.measure@1", False,
     [5, 6, 7], None),
    (f"{sid(M, 8)}/commands", "commands", "Fixture feature.fit_cylinder@1", False, [8], None),
    (f"{sid(M, 9)}/commands", "commands", "Fixture feature.fit_cylinder@1", False, [9], None),
])

FILES = {
    "base.json": BASE, "base.command.json": rows(BASE), "base.summary.json": BASE_BLOCKS,
    "macro.json": MACRO, "macro.command.json": rows(MACRO), "macro.summary.json": MACRO_BLOCKS,
}


def main():
    check = "--check" in sys.argv[1:]
    bad = []
    for name, doc in FILES.items():
        path, data = HERE / name, canon(doc)
        if not check:
            path.write_bytes(data)
        elif not path.exists() or path.read_bytes() != data:
            bad.append(name)
    if bad:
        sys.exit(f"differs: {', '.join(bad)}")


if __name__ == "__main__":
    main()
