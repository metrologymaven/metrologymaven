#!/usr/bin/env python3
"""Fixtures of spec node AUTO.PROG.INTERP (engine, step calls, operator steps, marks, debugger).

Writes canonical Command Programs (AUTO.PROG.FMT) over the demo commands of
fixtures/manifest/prog-demo.json, a binding, scripted replies of a fake bus, and the expected
invocation sequence. The expected sequence is a hand-written trace of the program (function
`trace`), not the output of any interpreter: every line follows from the program text, the
binding and the scripted replies by the rules of spec/auto/prog/interp/engine/NODE.md.

Quantity arguments: an exact decimal keeps its text and unit; a measured value is a binary64
number in SI, written in the canonical unit as Rust's `{:e}` text of the f64 nearest to the
decimal conversion (`sci`, checked against Python's repr digits).

Stdlib only. CC-BY-4.0 project data. `--check` fails if a committed file differs.
"""

import json
import sys
from decimal import Decimal
from pathlib import Path

HERE = Path(__file__).resolve().parent
OPER = HERE.parent / "operator"


def canon(v):
    """RFC 8785 for this data: ASCII keys; numbers are integers or short binary fractions, whose
    Python repr is their shortest text."""
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def sid(group, n):
    return f"0190d000-0000-7000-8000-{group:04x}{n:08x}"


def step(group, n, kind, **fields):
    return {"step_id": sid(group, n), "kind": kind, **fields}


def program(group, main, title, **over):
    p = {
        "format": "fid-program",
        "format_version": 1,
        "program_id": sid(group, 0),
        "meta": {"title": title},
        "params": [],
        "variables": [],
        "subroutines": [],
        "main": main,
    }
    p.update(over)
    return p


def lit(v):
    return {"literal": v}


def ex(v):
    return {"expr": v}


def sci(mm):
    """`{:e}` text of the f64 nearest to `mm` millimetres in metres."""
    x = float(Decimal(mm) / 1000)
    digits = Decimal(repr(x)).normalize().as_tuple()
    text = "".join(map(str, digits.digits))
    exp = digits.exponent + len(text) - 1
    return f"{text[0]}{'.' + text[1:] if len(text) > 1 else ''}e{exp}"


# ------------------------------------------------------------ loops-calls: AC-1

L = 1
LOOPS = program(
    L,
    [
        step(L, 1, "assign", var="total", expr="0"),
        step(L, 2, "loop", mode="counted", var="i", **{"from": "1", "to": "count", "step": "1"}, max_iterations=10, body=[
            step(L, 3, "invoke", command="probe.touch_point", major=2,
                 args={"index": ex("i"), "approach": lit("fast")}, bind="p"),
            step(L, 4, "if", branches=[
                {"cond": "p.deviation > tol", "body": [
                    step(L, 5, "call", subroutine="fix", args={"d": ex("p.deviation"), "n": ex("i")}, bind="r"),
                ]},
            ], else_body=[step(L, 6, "comment", text="within tolerance")]),
            step(L, 7, "assign", var="total", expr="total + 1"),
        ]),
        step(L, 8, "loop", mode="while", cond="total < 5", max_iterations=5, body=[
            step(L, 9, "assign", var="total", expr="total + 1"),
            step(L, 10, "call", subroutine="fix", args={"d": ex("0.25[mm]"), "n": ex("total")}, bind="again"),
            step(L, 11, "invoke", command="demo.measure", major=1,
                 args={"feature": lit("bore"), "samples": ex("again")}),
        ]),
        step(L, 12, "invoke", command="demo.read_status", major=1, args={}),
    ],
    "Loops, branches and calls",
    params=[
        {"name": "count", "type": "integer", "required": True, "default": 2},
        {"name": "tol", "type": "quantity", "quantity_kind": "length", "required": True},
    ],
    variables=[{"name": "total", "type": "int"}],
    subroutines=[{
        "name": "fix",
        "params": [{"name": "d", "type": "quantity<length>"}, {"name": "n", "type": "int"}],
        "returns": "int",
        "body": [
            step(L, 13, "invoke", command="demo.set_offset", major=2,
                 args={"axis": lit("z"), "note": ex('format("pass {}", n)'), "offset": ex("d")}),
            step(L, 14, "return", expr="n * 2"),
        ],
    }],
)
LOOPS_BINDING = {"count": 3, "tol": {"unit": "mm", "value": "0.5"}}
# One reply per invocation, in order. A deviation is in the schema's x-unit, millimetres.
LOOPS_RESULTS = [
    {"deviation": 0.125}, {"deviation": 0.75}, {}, {"deviation": 0.625}, {},  # the counted loop
    {}, {}, {}, {},  # two rounds of the while loop
    {"ready": True},
]


def call(n, path, command, args):
    return {"args": args, "command": command, "iteration_path": path, "step_id": sid(L, n)}


def trace():
    """The hand-written invocation sequence (see the module docs)."""
    def mm(v):
        return {"unit": "m", "value": sci(v)}

    return [
        # i = 1: 0.125 mm is within 0.5 mm, no call.
        call(3, [1], "probe.touch_point@2", {"approach": "fast", "index": 1}),
        # i = 2: 0.75 mm exceeds it: call 1 of the run, from iteration 2.
        call(3, [2], "probe.touch_point@2", {"approach": "fast", "index": 2}),
        call(13, [2, 1], "demo.set_offset@2", {"axis": "z", "note": "pass 2", "offset": mm("0.75")}),
        # i = 3: 0.625 mm: call 2.
        call(3, [3], "probe.touch_point@2", {"approach": "fast", "index": 3}),
        call(13, [3, 2], "demo.set_offset@2", {"axis": "z", "note": "pass 3", "offset": mm("0.625")}),
        # total is 3: two rounds of the while loop, total 4 then 5; calls 3 and 4.
        call(13, [1, 3], "demo.set_offset@2", {"axis": "z", "note": "pass 4", "offset": {"unit": "mm", "value": "0.25"}}),
        call(11, [1], "demo.measure@1", {"feature": "bore", "samples": 8}),
        call(13, [2, 4], "demo.set_offset@2", {"axis": "z", "note": "pass 5", "offset": {"unit": "mm", "value": "0.25"}}),
        call(11, [2], "demo.measure@1", {"feature": "bore", "samples": 10}),
        call(12, [], "demo.read_status@1", {}),
    ]


# After three steps of the debugger (S1, the loop header S2, S3) in the first iteration.
VARS_AFTER_3 = {
    "count": {"type": "int", "value": {"not_of_record": True, "t": "int", "v": "3"}},
    "i": {"type": "int", "value": {"not_of_record": True, "t": "int", "v": "1"}},
    "p": {
        "type": "record<probe.touch_point@2>",
        "value": {"not_of_record": True, "t": "record", "v": {"deviation": {
            "bits": "0x" + __import__("struct").pack(">d", float(Decimal("0.125") / 1000)).hex(),
            "kind": "length", "not_of_record": True, "t": "real"}}},
    },
    "tol": {"type": "quantity<length>", "value": {"not_of_record": True, "t": "dec", "unit": "mm", "v": "0.5"}},
    "total": {"type": "int", "value": {"not_of_record": True, "t": "int", "v": "0"}},
}

# ------------------------------------------------------------ endless loop and recursion

E = 2
ENDLESS = program(E, [
    step(E, 1, "loop", mode="while", cond="true", max_iterations=3, body=[
        step(E, 2, "invoke", command="demo.read_status", major=1, args={}),
    ]),
    step(E, 3, "invoke", command="demo.read_status", major=1, args={}),
], "A loop that never ends")

R = 3
RECURSE = program(R, [
    step(R, 1, "call", subroutine="again", args={}),
], "Recursion without a base case", subroutines=[{
    "name": "again", "params": [], "body": [
        step(R, 2, "invoke", command="demo.read_status", major=1, args={}),
        step(R, 3, "call", subroutine="again", args={}),
    ],
}])

# ------------------------------------------------------------ ten steps, one unknown command

T = 4
TEN = program(T, [
    step(T, n, "invoke", command="demo.set_offset", major=2,
         args={"axis": lit("x"), "note": lit(f"step {n}"), "offset": lit({"unit": "mm", "value": f"{n}"})})
    for n in range(1, 11)
], "Ten writes")

U = 5
UNKNOWN = program(U, [
    step(U, 1, "invoke", command="demo.read_status", major=1, args={}),
    step(U, 2, "invoke", command="demo.no_such_command", major=1, args={}),
], "An unknown command")

# ------------------------------------------------------------ marked (AUTO.PROG.INTERP.MARK)

M = 6
MARKED = program(M, [
    step(M, 1, "invoke", command="demo.read_status", major=1, args={}),
    step(M, 2, "invoke", command="demo.measure", major=1, args={"feature": lit("a"), "samples": lit(1)}, bind="a"),
    step(M, 3, "invoke", command="demo.measure", major=1, args={"feature": lit("b"), "samples": lit(2)}, bind="b"),
    step(M, 4, "comment", text="nothing"),
    step(M, 5, "invoke", command="demo.measure", major=1, args={"feature": lit("c"), "samples": lit(5)}, bind="c"),
    step(M, 6, "loop", mode="counted", var="k", **{"from": "1", "to": "2", "step": "1"}, max_iterations=2, body=[
        step(M, 8, "invoke", command="demo.measure", major=1, args={"feature": lit("d"), "samples": ex("k")}),
    ]),
    step(M, 7, "invoke", command="demo.set_offset", major=2,
         args={"axis": lit("y"), "note": lit("sum"), "offset": ex("a.deviation + c.deviation")}),
    step(M, 9, "invoke", command="demo.read_status", major=1, args={}),
    step(M, 10, "comment", text="end"),
], "Ten steps, three marked")

# ------------------------------------------------------------ operator (AUTO.PROG.INTERP.OPIN)

O = 7
TEMP_CHECK = program(O, [
    step(O, 1, "operator", descriptor={
        "format": "operator-v1",
        "prompt": "Read the part temperature.",
        "fields": [
            {"name": "temp", "label": "Temperature", "response": "quantity", "quantity_kind": "temperature",
             "unit": "°C", "rules": {"min": "18", "max": "22"}},
            {"name": "remark", "response": "text", "default": "none"},
        ],
    }),
    step(O, 2, "invoke", command="demo.set_offset", major=2,
         args={"axis": lit("z"), "note": ex('format("{} {}", temp, remark)'),
               "offset": lit({"unit": "mm", "value": "1"})}),
    step(O, 3, "operator", descriptor={"format": "operator-v1", "prompt": "Unclamp the part.", "fields": []}),
], "Operator reading", variables=[
    {"name": "temp", "type": "quantity<temperature>"}, {"name": "remark", "type": "string"},
])

FILES = {
    HERE / "loops-calls.json": LOOPS,
    HERE / "default.json": LOOPS_BINDING,
    HERE / "fake-results.json": LOOPS_RESULTS,
    HERE / "expected-invocations.json": trace(),
    HERE / "expected-vars-after-3.json": VARS_AFTER_3,
    HERE / "endless.json": ENDLESS,
    HERE / "recurse.json": RECURSE,
    HERE / "ten.json": TEN,
    HERE / "unknown.json": UNKNOWN,
    HERE / "marked.json": MARKED,
    OPER / "temp-check-run.json": TEMP_CHECK,
}


def main():
    check = "--check" in sys.argv[1:]
    bad = 0
    for path, value in FILES.items():
        data = canon(value)
        if check:
            if not path.exists() or path.read_bytes() != data:
                print(f"differs: {path}")
                bad = 1
        else:
            path.parent.mkdir(exist_ok=True)
            path.write_bytes(data)
    sys.exit(bad)


if __name__ == "__main__":
    main()
