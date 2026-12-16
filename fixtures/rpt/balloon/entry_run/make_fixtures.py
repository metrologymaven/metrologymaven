#!/usr/bin/env python3
"""Independent reference for RPT.BALLOON.ENTRY.RECORD (stdlib only; synthetic, CC-BY-4.0).

Writes `steps.json`: calls of `report.enter_reading@1` and `report.void_reading@1` one after the
other, each with the event it must journal, or the error it must fail with. The characteristics are
those that `../char/make_fixtures.py` creates, the gauges those of `../gauge_register`.

Rules of an entry, in the order of the checks: note 1 to 500 bytes; characteristic known; value at
most 64 bytes, a decimal number and one unit of the characteristic's kind; gauge given, known on the
UTC day of the entry, of the same kind of unit, not retired; no result for the characteristic in the
run; governing spec; uncertainty statement of the class that the gauge check gives.

The SI value is the exact product of decimal and unit factor, rounded once to binary64; a zero has no
sign. The flags: `gauge_calibration_overdue` if the day is after the due date, `exceeds_resolution` if
more decimals were typed than the gauge shows in that unit (rules of `../gauge_register`).

The record is the `fid.gdt-result/3` form of `fixtures/gdt/record/make_cases.py`: no DMT row, the
defaults profile as the only rule. The event has it without `journal_entry`. `@KERNEL@` stands for the
version of the software.

What UNC says is given here, not computed: rule `dr:simple-acceptance@1` for the first diameter, none
for the others; for the model of G-02 the declared UEC-1 statement of
`fixtures/unc/stmt/valid/uec1_declared.json` and the outcome CONFORMS; without a statement
NOT_DECIDABLE(u_missing). The model of G-06 is the same, but its register says UEC-3: refused.

Usage: make_fixtures.py [--check]
"""

import hashlib
import importlib.util
import json
import re
import sys
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).resolve().parent
FIXTURES = HERE.parents[2]


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


rec = load("make_cases", FIXTURES / "gdt" / "record" / "make_cases.py")
reg = load("gauges", HERE.parent / "gauge_register" / "make_fixture.py")
chars = {
    s["name"]: s["event"]["characteristic"]["characteristic"]["id"]
    for s in json.loads((HERE.parent / "char" / "steps.json").read_text(encoding="utf-8"))["steps"]
    if s.get("event")
}
KIND = {"diameter": "Diameter", "position_mmc": "Position", "angle": "Angle", "profile": "SurfaceProfile"}
RULE = "dr:simple-acceptance@1"
STATEMENT = (FIXTURES / "unc" / "stmt" / "valid" / "uec1_declared.json").read_bytes()
OPERATOR = "human:inspector-7"
ANGULAR = {"angle"}


def untrusted(text):
    return {"text": text, "untrusted": True}


def si_bits(number, unit):
    value = float(Fraction(number) * reg.kind_of(unit)[unit])
    return rec.bits(value if value else 0.0)


def no_uncertainty():
    u = dict.fromkeys(("method", "statement", "unit", "u_std", "expanded", "interval"))
    return {**u, "class": "UEC-0", "uec0_reason": "u_missing", "claimed": False, "declared_input": False,
            "uncharacterized_input": False}


def decision(name, u):
    if name != "diameter":
        return {"source": "gdt_not_decidable", "rule": None, "outcome": "NOT_DECIDABLE", "reason": "no_rule_bound",
                "basis": None}
    if u["statement"] is None:
        return {"source": "unc", "rule": RULE, "outcome": "NOT_DECIDABLE", "reason": "u_missing", "basis": None}
    keys = ("class", "method", "claimed", "declared_input", "uncharacterized_input", "statement")
    return {"source": "unc", "rule": RULE, "outcome": "CONFORMS", "reason": None, "basis": {k: u[k] for k in keys}}


steps, live, taken, names = [], {}, set(), {}


def step(**s):
    assert s["name"] not in {x["name"] for x in steps}
    steps.append(s)


def reading_id():
    return "01930000-00ee-7000-8000-%012x" % (len(steps) + 1)


def entry(rid, char, value, gauge, run, at, note=None, stage=None):
    """The reading and its record, as the event has them. `../entry_five_parts` uses it too."""
    number, unit = re.fullmatch(r"([+-]?(?:[0-9]+\.?[0-9]*|\.[0-9]+)) *([^ 0-9]\S*)", value).groups()
    assert (reg.kind_of(unit) is reg.ANGLES) == (char in ANGULAR)
    checked = reg.check(gauge, at[:10], unit)["result"]
    assert checked["status"] == "active"
    flags = []
    if len(number.partition(".")[2]) > int(checked["max_decimals"]):
        flags.append("exceeds_resolution")
    if checked["calibration"] == "overdue":
        flags.append("gauge_calibration_overdue")
    flags.sort(key=["gauge_calibration_overdue", "exceeds_resolution"].index)
    reading = {
        "characteristic": chars[char], "entered_at": at, "flags": flags, "gauge": gauge, "id": rid,
        "note": None if note is None else untrusted(note), "operator": OPERATOR, "run": run, "value": untrusted(value),
        **({} if stage is None else {"stage": stage}),
    }
    u = rec.uncertainty(STATEMENT) if checked["uncertainty"]["class"] == "UEC-1" else no_uncertainty()
    block = rec.interpretation()
    block["interpretation_rules"] = [r for r in block["interpretation_rules"] if r["kind"] == "profile"]
    record = {
        "schema": "fid.gdt-result/3", "run": run, "characteristic": chars[char], "measurand": f"reading({KIND[char]})",
        "evaluation_basis": "DIRECT_READING",
        "value": {"value": si_bits(number, unit), "unit": "si:rad" if char in ANGULAR else "si:m"},
        "uncertainty": u, "decision": decision(char, u), "spec": {**rec.INPUTS["spec"], "inherited_from": "plan"},
        "algorithm": "core.unit.normalise@1.0.0", "kernel_version": "@KERNEL@",
        "input_digests": [rec.sha(rec.jcs(reading))], "dmt_row": None, "operator_chain_digest": None,
        "dmt_digest": None, **block,
        **({} if stage is None else {"schema": "fid.gdt-result/4", "stage": stage}),
    }
    return {"reading": reading, "record": record}


def enter(name, char, value, gauge, run="r1", at="2026-05-01T08:15:00Z", note=None, dry_run=False, error=None):
    """An entry. `error` is one that the rules below do not find themselves."""
    params = {"char": chars.get(char, char), "run": run, "value": value}
    params.update({k: v for k, v in (("gauge", gauge), ("note", note)) if v is not None})
    rid = reading_id()
    call = {"command": "enter", "name": name, "id": rid, "at": at, "dry_run": dry_run, "params": params}
    if error:
        return step(**call, error=error)
    made = entry(rid, char, value, gauge, run, at, note)
    assert (char, run) not in taken
    if not dry_run:
        taken.add((char, run))
        live[rid] = (char, run)
        names[name] = rid
    step(**call, event={"kind": "report.enter_reading@1", **made})


def void(name, reading, reason, at="2026-05-02T09:00:00Z", dry_run=False, error=None):
    rid = names.get(reading, reading)
    call = {"command": "void", "name": name, "at": at, "dry_run": dry_run, "params": {"reading": rid, "reason": reason}}
    if error:
        return step(**call, error=error)
    if not dry_run:
        taken.remove(live.pop(rid))
    info = {"at": at, "by": OPERATOR, "reason": untrusted(reason)}
    step(**call, event={"kind": "report.void_reading@1", "reading": rid, "void": info})


def main():
    enter("dry_run", "diameter", "12.009 mm", "G-02", dry_run=True)
    enter("ac1", "diameter", "12.009 mm", "G-02")
    enter("second", "diameter", "12.010 mm", "G-02", error="report.reading_exists")
    enter("last_day", "diameter", "12.009 mm", "G-02", run="r2", at="2026-06-30T23:59:59Z")
    enter("ac3_overdue", "diameter", "12.009 mm", "G-02", run="r3", at="2026-07-01T00:00:00Z")
    enter("ac4_decimals", "diameter", "12.0091 mm", "G-02", run="r4")
    enter("both_flags", "diameter", ".47275in", "G-01", run="r5", at="2027-01-01T00:00:00Z", note="burr at the edge")
    enter("no_rule", "position_mmc", "0.12   mm", "G-01")
    enter("micrometres", "profile", "+120. um", "G-01")
    enter("negative_zero", "profile", "-0.00 mm", "G-01", run="r2")
    enter("negative", "profile", "-.03 mm", "G-04", run="r3")
    enter("negative_point", "profile", "-5. um", "G-01", run="r4")
    enter("metres", "profile", "0.0000125 m", "G-04", run="r5")
    enter("centimetres", "profile", "-0.00125 cm", "G-04", run="r6")
    enter("thou", "profile", "0.5 thou", "G-04", run="r7")
    enter("angle", "angle", "45.25 deg", "Bevel protractor 5'")
    enter("minutes", "angle", "2715 arcmin", "Bevel protractor 5'", run="r2")

    enter("no_gauge", "diameter", "12.009 mm", None, run="r9", error="report.reading_without_gauge")
    for name, value in (
        ("letter_o", "12.0O9 mm"), ("seconds", "12.009 s"), ("comma", "12,009 mm"), ("no_unit", "12.009"),
        ("nothing", ""), ("only_unit", "mm"), ("exponent", "1.2e1 mm"), ("two_numbers", "12 009 mm"),
        ("two_units", "12.009 mm mm"), ("degrees", "12.009 deg"), ("leading_space", " 12.009 mm"),
        ("trailing_space", "12.009 mm "), ("two_points", "12.0.09 mm"), ("tab", "12.009\tmm"),
        ("only_point", ". mm"), ("signs", "+-1 mm"), ("sign_after", "1- mm"),
        ("long", "12.009" + "0" * 56 + " mm"),
    ):
        enter(name, "diameter", value, "G-02", run="r9", error="report.reading_invalid")
    enter("longest", "diameter", "12.009" + "0" * 55 + " mm", "G-02", run="r6")
    enter("retired", "diameter", "12.009 mm", "G-03", run="r9", error="report.gauge_retired")
    enter("retired_other_unit", "angle", "45.25 deg", "G-03", run="r9", error="report.gauge_retired")
    enter("unknown_gauge", "diameter", "12.009 mm", "G-99", run="r9", error="report.gauge_unknown")
    enter("not_yet_a_gauge", "diameter", "12.009 mm", "G-01", run="r9", at="2025-12-31T23:59:59Z",
          error="report.gauge_unknown")
    enter("other_gauge_unit", "angle", "45.25 deg", "G-01", run="r9", error="report.unit_incompatible")
    enter("other_class", "angle", "45.25 deg", "G-06", run="r9", error="report.uncertainty_mismatch")
    enter("unknown_char", "c-9", "12.009 mm", "G-02", run="r9", error="report.not_found")
    enter("no_spec", "iso_without_default", "0.1 mm", "G-01", run="r9", error="governing_spec_missing")
    enter("empty_note", "diameter", "12.009 mm", "G-02", run="r9", note="", error="report.text_invalid")
    enter("long_note", "diameter", "12.009 mm", "G-02", run="r9", note="ä" * 250 + "x", error="report.text_invalid")
    enter("longest_note", "diameter", "12.009 mm", "G-02", run="r7", note="ä" * 250)
    enter("bad_run", "diameter", "12.009 mm", "G-02", run="r 9", error="report.bad_params")
    enter("bad_gauge", "diameter", "12.009 mm", " G-02", run="r9", error="report.bad_params")

    void("no_reason", "ac1", "", error="report.text_invalid")
    void("long_reason", "ac1", "x" * 501, error="report.text_invalid")
    void("no_such_reading", "01930000-00ee-7000-8000-0000000000ff", "x", error="report.not_found")
    void("void_dry_run", "ac1", "gauge dropped", dry_run=True)
    void("ac6_void", "ac1", "gauge dropped")
    void("void_again", "ac1", "gauge dropped", error="report.already_voided")
    enter("read_again", "diameter", "12.011 mm", "G-02", at="2026-05-02T09:05:00Z")
    void("void_second", "read_again", "wrong part", at="2026-05-02T09:06:00Z")
    enter("third", "diameter", "12.012 mm", "G-02", at="2026-05-02T09:07:00Z")

    start = {"operator": OPERATOR, "steps": steps}
    data = json.dumps(start, sort_keys=True, indent=1, ensure_ascii=False).encode("utf-8") + b"\n"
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
