#!/usr/bin/env python3
"""Independent reference for RPT.BALLOON.ENTRY.SERIES (stdlib only; synthetic, CC-BY-4.0).

Writes `steps.json`: calls of `report.enter_series_reading@1` one after the other, each with the event
it must journal, or the error it must fail with. Between them are some calls of the commands for one
reading. Characteristics, gauges and the rules of a single reading are those of `../entry_run`.

A series has values `STAGE=VALUE`: the stage is what stands before the first `=`. `stages` lists the
stages of each run. Checks of the whole series come first and give the error of a single reading: 1 to
500 values, characteristic known, gauge given, known and not retired, governing spec. Then each value
is checked, and `failures` has one `[index, code]` for each that fails, in the order of the series:
`report.bad_params` (no `=`, or the stage is not an ID), `report.stage_not_in_run`,
`report.stage_repeated`, or what a single reading gives.

The event has one reading with its record for each value, in the order of the series. Both name the
stage; the schema of such a record is `fid.gdt-result/4`. `warnings` has `[index, code]`.

Usage: make_fixtures.py [--check]
"""

import importlib.util
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("entry_run", HERE.parent / "entry_run" / "make_fixtures.py")
one = importlib.util.module_from_spec(spec)
spec.loader.exec_module(one)

STAGES = {"r1": ["S1", "S2", "S3", "S4", "S5"], "r2": ["S1", "S2", "S3", "part-10", "part-2"], "r3": []}
CODES = {"gauge_calibration_overdue": "report.gauge_calibration_overdue",
         "exceeds_resolution": "report.reading_exceeds_resolution"}
MAY = "2026-05-01T08:15:00Z"
steps, taken, ids = [], {}, {}


def reading_id(index=0):
    return "01930000-00ef-7000-8000-%06x%06x" % (len(steps) + 1, index + 1)


def step(**s):
    assert s["name"] not in {x["name"] for x in steps}
    steps.append(s)


def series(name, values, char="diameter", gauge="G-02", run="r1", at=MAY, dry_run=False, error=None, failures=None):
    params = {"char": one.chars.get(char, char), "run": run, "values": values}
    if gauge is not None:
        params["gauge"] = gauge
    call = {"command": "series", "name": name, "ids": [reading_id(i) for i in range(len(values))], "at": at,
            "dry_run": dry_run, "params": params}
    if error:
        return step(**call, error=error)
    if failures:
        return step(**call, error="report.series_invalid", failures=failures)
    readings, warnings, seen = [], [], set()
    for index, typed in enumerate(values):
        stage, value = typed.split("=", 1)
        assert stage in STAGES[run] and stage not in seen
        assert (char, run, stage) not in taken and (char, run, None) not in taken
        seen.add(stage)
        made = one.entry(call["ids"][index], char, value, gauge, run, at, stage=stage)
        warnings += [[index, CODES[flag]] for flag in made["reading"]["flags"]]
        readings.append(made)
    if not dry_run:
        for stage, made in zip([v.split("=", 1)[0] for v in values], readings):
            taken[(char, run, stage)] = made["reading"]["id"]
            ids[f"{name}/{stage}"] = made["reading"]["id"]
    step(**call, warnings=warnings, event={"kind": "report.enter_series_reading@1", "readings": readings})


def enter(name, value, char="diameter", gauge="G-02", run="r1", at=MAY, error=None):
    """A reading of the whole run, which has no stage."""
    rid = reading_id()
    params = {"char": one.chars[char], "run": run, "value": value, "gauge": gauge}
    call = {"command": "enter", "name": name, "id": rid, "at": at, "dry_run": False, "params": params}
    if error:
        return step(**call, error=error)
    assert not any(key[:2] == (char, run) for key in taken)
    taken[(char, run, None)] = rid
    step(**call, event={"kind": "report.enter_reading@1", **one.entry(rid, char, value, gauge, run, at)})


def void(name, reading, reason, at="2026-05-02T09:00:00Z"):
    rid = ids[reading]
    key = next(k for k, v in taken.items() if v == rid)
    del taken[key]
    info = {"at": at, "by": one.OPERATOR, "reason": one.untrusted(reason)}
    step(command="void", name=name, at=at, dry_run=False, params={"reading": rid, "reason": reason},
         event={"kind": "report.void_reading@1", "reading": rid, "void": info})


def main():
    five = ["S1=12.004mm", "S2=12.006mm", "S3=12.011mm", "S4=12.002mm", "S5=12.019mm"]
    invalid, absent, twice = "report.reading_invalid", "report.stage_not_in_run", "report.stage_repeated"
    params, exists = "report.bad_params", "report.reading_exists"

    series("dry_run", five, dry_run=True)
    series("ac2", [*five[:2], "S3=12,011mm", five[3], "S5="], failures=[[2, invalid], [4, invalid]])
    series("ac3_twice", [*five[:2], "S2=12.006mm", *five[2:]], failures=[[2, twice]])
    series("not_in_run", ["S6=12.004mm", "s1=12.004mm", five[1]], failures=[[0, absent], [1, absent]])
    series("no_stages", five[:2], run="r3", failures=[[0, absent], [1, absent]])
    series("unknown_run", five[:1], run="r4", failures=[[0, absent]])
    series("every_fault", ["S1=12.004 s", "S9=12.004 mm", "S2=12.006 mm", "S2=1 mm", "S 3=1 mm", "12.002 mm",
                           "=12.1 mm", "S4=12=1 mm", "S5 =1 mm"],
           failures=[[0, invalid], [1, absent], [3, twice], [4, params], [5, params], [6, params], [7, invalid],
                     [8, params]])
    # The second value for a stage is refused even if the first one is.
    series("twice_invalid", ["S1=x", "S1=12.004 mm"], failures=[[0, invalid], [1, twice]])

    # What concerns the whole series is refused once, whatever the values are.
    series("empty", [], error=params)
    series("bad_run", five, run="r 1", error=params)
    series("bad_gauge", five, gauge=" G-02", error=params)
    series("unknown_char", ["x"], char="c-9", error="report.not_found")
    series("no_gauge", ["x"], gauge=None, error="report.reading_without_gauge")
    series("unknown_gauge", ["x"], gauge="G-99", error="report.gauge_unknown")
    series("retired", ["x"], gauge="G-03", error="report.gauge_retired")
    series("no_spec", ["x"], char="iso_without_default", gauge="G-01", error="governing_spec_missing")
    # The unit is typed with each value.
    series("other_unit", ["S1=45.25 deg", "S2=1 mm"], char="angle", gauge="G-01",
           failures=[[0, "report.unit_incompatible"], [1, invalid]])
    series("other_class", ["S1=45.25 deg"], char="angle", gauge="G-06",
           failures=[[0, "report.uncertainty_mismatch"]])

    series("ac1", five)
    series("again", ["S5=12.019mm", "S1=12.004mm"], failures=[[0, exists], [1, exists]])
    # Not in the order of the stages of the run; overdue; two values with too many decimals.
    series("warnings", ["part-2=12.0041 mm", "S1=.47275in", "part-10=12.0062 mm"], run="r2",
           at="2026-07-01T00:00:00Z")
    series("one_taken", ["S2=12.004 mm", "S1=12.004 mm"], run="r2", failures=[[1, exists]])
    series("one_left", ["S2=12.004 mm"], run="r2")
    series("no_rule", ["S2=0.12 mm", "S1=-5. um"], char="profile", gauge="G-01")

    # A characteristic has one result for the whole run or one for each stage, never both.
    enter("whole_run_late", "12.010 mm", error=exists)
    enter("whole_run", "0.12 mm", char="profile", gauge="G-01", run="r2")
    series("stages_late", ["S2=0.12 mm", "S1=0.10 mm"], char="profile", gauge="G-01", run="r2",
           failures=[[0, exists], [1, exists]])
    # One part is measured again.
    void("void_s3", "ac1/S3", "gauge dropped")
    series("s3_again", ["S3=12.012mm"], at="2026-05-02T09:05:00Z")
    series("s3_once_more", ["S3=12.012mm"], at="2026-05-02T09:06:00Z", failures=[[0, exists]])

    out = {"operator": one.OPERATOR, "stages": STAGES, "steps": steps}
    data = json.dumps(out, sort_keys=True, indent=1, ensure_ascii=False).encode("utf-8") + b"\n"
    path = HERE / "steps.json"
    if "--check" in sys.argv[1:]:
        if not path.exists() or path.read_bytes() != data:
            print("stale: steps.json")
            return 1
        print(f"steps.json up to date ({len(steps)} steps)")
    else:
        path.write_bytes(data)
    return 0


if __name__ == "__main__":
    sys.exit(main())
