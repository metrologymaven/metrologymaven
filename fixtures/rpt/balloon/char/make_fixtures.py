#!/usr/bin/env python3
"""Independent reference for RPT.BALLOON.CHAR (stdlib only; synthetic, CC-BY-4.0).

Writes `steps.json`: calls of `report.add_char_balloon@1` one after the other, each with the result
it must give and the event it must journal, or the error it must fail with. The sheets are those of
`../two_sheet_drawing` (S1 and S2, 42000 x 29700, one drawing revision). The plans are those of
`fixtures/gdt/spec/plan_asme.fidproj`: `plan-1` hands down an ASME governing spec, `plan-2` none.

Rules, in the order of the checks: parameters; dialect stated; kind supported; a nominal unless
there are limits of size; characteristic valid
and its lower limit not above the upper one; stated dialect that of the governing spec; then the
rules of the balloon register (see `../two_sheet_drawing/make_fixture.py`).

The event has the events of the two commands it stands for, the dialect, and the SHA-256 of all that.

Characteristic IDs come from the test clock and seeded counter source of
`fixtures/gdt/ident/make_fixtures.py`. A call takes the next one when the characteristic is right,
even if the call then fails. Balloon IDs are `<clock>-7SSS-8000-00000000SSSS` with a sequence
number; a call takes the next one when every check has passed.

Usage: make_fixtures.py [--check]
"""

import hashlib
import importlib.util
import json
import sys
from copy import deepcopy
from pathlib import Path

HERE = Path(__file__).resolve().parent
GDT = HERE.parents[2] / "gdt"
CLOCK_MS = 1_765_600_000_000
SEED = 809
REV = "01930000-00d0-7000-8000-000000000001"
SHEETS = {"S1": "01930000-005e-7000-8000-000000000001", "S2": "01930000-005e-7000-8000-000000000002"}

loader = importlib.util.spec_from_file_location("ident", GDT / "ident" / "make_fixtures.py")
ident = importlib.util.module_from_spec(loader)
loader.loader.exec_module(ident)

project = json.loads((GDT / "spec" / "plan_asme.fidproj").read_text(encoding="utf-8"))
HANDED_DOWN = {**project["plan_defaults"]["plan-1"], "inherited_from": "plan"}


def q(text, unit="mm"):
    return {"text": text, "unit": unit}


def size(kind, nominal, upper, lower, as_limits=False):
    """A dimension with deviations, or with limits of size."""
    quantity = "angular" if nominal["unit"] in ("deg", "arcmin") else "linear"
    target = "angle" if quantity == "angular" else "length"
    limits = {"max": upper, "min": lower, "as_limits": as_limits}
    return {
        "kind": {"qif": kind},
        "definition": {},
        "dimension": {"limits": {quantity: limits}},
        "nominal": {"target": {target: nominal}},
    }


def datum(label, precedence):
    inner = {"component": "ACTUAL", "label": label, "material": "NONE"}
    return {"datum": {"datum": inner}, "precedence": {"known": precedence}}


DIAMETER = size("Diameter", q("12.000"), q("+0.018"), q("0"))
POSITION = {
    "kind": {"qif": "Position"},
    "definition": {"name": "Bolt circle"},
    "fcf": {
        "symbol": "Position",
        "segments": [
            {
                "tolerance": q("0.25"),
                "zone_shape": {"diametrical": {}},
                "material": "MAXIMUM",
                "datums": [datum("A", "PRIMARY"), datum("B", "SECONDARY")],
            }
        ],
    },
}
FLATNESS = {
    "kind": {"qif": "Flatness"},
    "definition": {},
    "fcf": {"symbol": "Flatness", "segments": [{"tolerance": q("0.002", "in")}]},
}
THREAD = {"kind": {"qif": "Thread"}, "definition": {"name": "M6"}}

char_ids = iter(ident.draw(CLOCK_MS, SEED, 40))
sequence = iter(range(1, 100))
numbers = {}  # balloon ID -> number
steps = []


def balloon_id():
    n = next(sequence)
    return f"{CLOCK_MS >> 16:08x}-{CLOCK_MS & 0xFFFF:04x}-7{n:03x}-8000-{n:012x}"


def canonical(value):
    # The fixture's values are objects, lists, ASCII keys, strings, booleans and null, for which
    # this is RFC 8785.
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def params(characteristic, plan="plan-1", dialect="ASME", sheet="S1", anchor=(1000, 2000), **more):
    points = {"anchor": anchor, "label": more.pop("label", (anchor[0] + 500, anchor[1]))}
    out = {k: {"x": str(x), "y": str(y)} for k, (x, y) in points.items()}
    out.update(characteristic=deepcopy(characteristic), plan=plan, drawing_rev=REV, sheet=SHEETS.get(sheet, sheet))
    if dialect is not None:
        out["dialect"] = dialect
    out.update(more)
    return out


def made(name, call, dry_run=False):
    """A call that succeeds."""
    char, bal = next(char_ids), balloon_id()
    asked, insert = call.get("number"), call.get("mode") == "insert"
    number = int(asked) if asked else max(numbers.values(), default=0) + 1
    if not dry_run:
        for other in numbers:
            if insert and numbers[other] >= number:
                numbers[other] += 1
        assert number not in numbers.values()
        numbers[bal] = number
    characteristic = {**deepcopy(call["characteristic"]), "id": char}
    spec = HANDED_DOWN if call["plan"] == "plan-1" else None
    zone = {"text": call["zone"], "untrusted": True} if call.get("zone") else None
    balloon = {
        "anchor": call["anchor"],
        "characteristic": char,
        "drawing_rev": REV,
        "id": bal,
        "label": call["label"],
        "number": str(number),
        "sheet": call["sheet"],
        "zone": zone,
    }
    result = {
        "balloon": balloon,
        "branch": "working",
        "characteristic": characteristic,
        "dialect": call["dialect"],
        "dry_run": dry_run,
        "governing_spec": spec,
        "plan": call["plan"],
    }
    step = {"name": name, "dry_run": dry_run, "params": call, "result": result}
    if not dry_run:
        digest = hashlib.sha256(canonical(balloon)).hexdigest()
        step["event"] = {
            "balloon": {
                **balloon,
                "insert": insert,
                "kind": "report.add_balloon@1",
                "requested": asked,
                "result_digest": f"sha256:{digest}",
            },
            "characteristic": {
                "branch": "working",
                "characteristic": characteristic,
                "command": "gdt.create_characteristic@1",
                "governing_spec": spec,
                "plan": call["plan"],
                "principal": "human",
                "qpid": {"source": "assigned", "text": char},
            },
            "dialect": call["dialect"],
            "kind": "report.add_char_balloon@1",
        }
        whole = hashlib.sha256(canonical(step["event"])).hexdigest()
        step["event"]["result_digest"] = f"sha256:{whole}"
        step["numbers"] = sorted([[str(n), b] for b, n in numbers.items()], key=lambda e: int(e[0]))
    steps.append(step)


def refused(name, call, error, char_id_taken=False):
    if char_id_taken:
        next(char_ids)
    steps.append({"name": name, "dry_run": False, "params": call, "error": error})


def main():
    made("dry_run", params(DIAMETER), dry_run=True)
    made("diameter", params(DIAMETER))
    made("position_mmc", params(POSITION, sheet="S2", anchor=(0, 0), zone="B4"))
    made("iso_without_default", params(FLATNESS, plan="plan-2", dialect="ISO", number="10"))
    width = size("Width", q("25.5"), q("25.6"), q("25.4"), as_limits=True)
    made("insert", params(width, number="2", mode="insert", anchor=(41000, 29700)))
    one_size = size("Diameter", q("12.7"), q("0.5", "in"), q("12.7"), as_limits=True)
    made("equal_limits_in_two_units", params(one_size))
    angle = size("Angle", q("45", "deg"), q("30", "arcmin"), q("-0.5", "deg"))
    made("angle", params(angle))
    profile = {**deepcopy(FLATNESS), "kind": {"qif": "SurfaceProfile"}}
    profile["fcf"]["symbol"] = "SurfaceProfile"
    made("profile", params(profile, anchor=(5, 5)))

    refused("no_dialect", params(DIAMETER, dialect=None), "report.dialect_missing")
    refused("null_dialect", {**params(DIAMETER), "dialect": None}, "report.dialect_missing")
    refused("misspelt_dialect", params(DIAMETER, dialect="asme"), "report.bad_params")
    refused("other_dialect", params(DIAMETER, dialect="ISO"), "report.dialect_conflict", True)
    refused("thread", params(THREAD), "report.char_type_unsupported")
    texture = {"kind": {"qif": "SurfaceTexture"}, "definition": {}}
    refused("surface_texture", params(texture), "report.char_type_unsupported")
    force = {"kind": {"qif": "UserDefinedForce"}, "definition": {}, "what_to_measure": "Pull-out force"}
    refused("force", params(force), "report.char_type_unsupported")
    point = {"owner": "scan.cmp", "kind": "comparison_point", "schema_version": "1.0.0", "payload": {}}
    refused(
        "extension", params({"kind": {"extension": point}, "definition": {}}), "report.char_type_unsupported"
    )

    for name, limits in {
        "deviations_without_nominal": {"linear": {"max": q("+0.018"), "min": q("0"), "as_limits": False}},
        "fit_without_nominal": {"fit": {"zone": "HOLE", "form": "H", "grade": "7"}},
        "defined_deviations_without_nominal": {"defined": {"definition": "general", "as_limits": False}},
    }.items():
        bare = {"kind": {"qif": "Diameter"}, "definition": {}, "dimension": {"limits": limits}}
        refused(name, params(bare), "report.nominal_missing")

    angle = size("Angle", q("45", "deg"), q("1", "deg"), q("-1", "deg"))
    del angle["nominal"]
    refused("angle_without_nominal", params(angle), "report.nominal_missing")

    refused("reversed", params(size("Diameter", q("12"), q("0"), q("0.018"))), "invalid_characteristic")
    inches = size("Width", q("25.4"), q("0.0039", "in"), q("0.1"))
    refused("reversed_in_two_units", params(inches), "invalid_characteristic")
    minutes = size("Angle", q("45", "deg"), q("30", "arcmin"), q("0.51", "deg"))
    refused("reversed_angles", params(minutes), "invalid_characteristic")
    five = deepcopy(POSITION)
    five["fcf"]["segments"] *= 5
    refused("five_segments", params(five), "invalid_fcf")
    refused("id_in_input", params({**DIAMETER, "id": "x"}), "invalid_characteristic")
    refused("no_such_plan", params(DIAMETER, plan="plan-9"), "plan_not_found")
    refused("bad_plan_id", params(DIAMETER, plan=""), "bad_request")

    refused("number_taken", params(DIAMETER, number="1"), "report.balloon_number_taken", True)
    refused("off_sheet", params(DIAMETER, anchor=(42001, 100)), "report.balloon_off_sheet", True)
    refused("no_such_sheet", params(DIAMETER, sheet=REV), "report.not_found", True)
    refused("long_zone", params(DIAMETER, zone="x" * 17), "report.text_invalid", True)
    refused("insert_without_number", params(DIAMETER, mode="insert"), "report.bad_params", True)
    refused("unknown_parameter", params(DIAMETER, x="1"), "report.bad_params")
    refused("no_characteristic", {k: v for k, v in params(DIAMETER).items() if k != "characteristic"}, "report.bad_params")
    made("after_the_refusals", params(DIAMETER))
    bare = size("Diameter", q("12"), q("12.1"), q("12.0"), as_limits=True)
    del bare["nominal"]
    made("limits_of_size_without_nominal", params(bare))

    start = {"clock_ms": str(CLOCK_MS), "seed": str(SEED), "drawing_rev": REV, "sheets": SHEETS, "steps": steps}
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
