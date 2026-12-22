#!/usr/bin/env python3
"""Independent reference for the GDT.CHAR.MODEL.CMDS fixture (stdlib only).

Writes `steps.json`: calls of `gdt.create_characteristic@1` and `gdt.edit_characteristic@1` one
after the other, each with the characteristic it must give and the event it must journal, or the
error it must fail with. The expected characteristics are written out or changed here directly, not
by following field paths. The steps start from `fixtures/gdt/spec/plan_asme.fidproj`, where
`plan-1` has a default governing spec and `plan-2` has none.

New identities come from the test clock and the seeded counter source that
`fixtures/gdt/ident/make_fixtures.py` describes.

Usage: make_fixtures.py [--check]
"""

import importlib.util
import json
import sys
from copy import deepcopy
from pathlib import Path

HERE = Path(__file__).resolve().parent
GDT = HERE.parents[1]
CLOCK_MS = 1_765_600_000_000
SEED = 805
IMPORTED = "4F2A9C3E-1B7D-4E8A-9C21-7D3B5E6F8A10"

loader = importlib.util.spec_from_file_location("ident", GDT / "ident" / "make_fixtures.py")
ident = importlib.util.module_from_spec(loader)
loader.loader.exec_module(ident)

project = json.loads((GDT / "spec" / "plan_asme.fidproj").read_text(encoding="utf-8"))
HANDED_DOWN = {**project["plan_defaults"]["plan-1"], "inherited_from": "plan"}


def mm(text):
    return {"text": text, "unit": "mm"}


def datum(label, precedence, material="NONE"):
    inner = {"component": "ACTUAL", "label": label, "material": material}
    return {"datum": {"datum": inner}, "precedence": {"known": precedence}}


ROUND = {"diametrical": {}}
DATUMS = [datum("A", "PRIMARY"), datum("B", "SECONDARY", "MAXIMUM"), datum("C", "TERTIARY")]
POSITION = {
    "kind": {"qif": "Position"},
    "definition": {"name": "Bolt circle", "designator": "12"},
    "fcf": {
        "symbol": "Position",
        "segments": [{"tolerance": mm("0.25"), "zone_shape": ROUND, "material": "MAXIMUM", "datums": DATUMS}],
    },
    "ext_attrs": [{"name": "note", "value": "4x"}],
}
DIAMETER = {
    "kind": {"qif": "Diameter"},
    "definition": {},
    "dimension": {"limits": {"linear": {"max": mm("0.018"), "min": mm("0"), "as_limits": False}}},
    "nominal": {"target": {"length": mm("12.000")}},
}
POINT = {
    "kind": {
        "extension": {
            "owner": "scan.cmp",
            "kind": "comparison_point",
            "schema_version": "1.0.0",
            "payload": {"point": [1, 2.5, None]},
        }
    },
    "definition": {},
}

ids = iter(ident.draw(CLOCK_MS, SEED, 8))
steps = []
state = {}


def create(name, plan, given, who="human", dry_run=False, qpid=None):
    """A call that succeeds. Returns the new ID."""
    new = qpid.lower() if qpid else next(ids)
    made = {**deepcopy(given), "id": new}
    branch = "working"
    spec = HANDED_DOWN if plan == "plan-1" else None
    params = {"plan": plan, "characteristic": deepcopy(given)}
    if qpid:
        params["qpid"] = qpid
    origin = {"source": "imported" if qpid else "assigned", "text": qpid or new}
    step = {
        "name": name,
        "command": "gdt.create_characteristic@1",
        "principal": who,
        "dry_run": dry_run,
        "params": params,
        "result": {"branch": branch, "characteristic": made, "dry_run": dry_run, "governing_spec": spec, "plan": plan},
    }
    if not dry_run:
        step["event"] = {
            "branch": branch,
            "characteristic": made,
            "command": "gdt.create_characteristic@1",
            "governing_spec": spec,
            "plan": plan,
            "principal": who,
            "qpid": origin,
        }
        state[(branch, new)] = made
    steps.append(step)
    return new


def edit(name, char, fields, after, who="human", dry_run=False):
    """A call that succeeds and leaves the characteristic as `after`."""
    branch = "working"
    made = {**deepcopy(after), "id": char.lower()}
    step = {
        "name": name,
        "command": "gdt.edit_characteristic@1",
        "principal": who,
        "dry_run": dry_run,
        "params": {"char": char, "set": [{"path": p, "value": deepcopy(v)} for p, v in fields]},
        "result": {"branch": branch, "characteristic": made, "dry_run": dry_run},
    }
    if not dry_run:
        step["event"] = {
            "branch": branch,
            "characteristic": made,
            "command": "gdt.edit_characteristic@1",
            "principal": who,
        }
    steps.append(step)


def refused(name, command, params, error, who="human"):
    steps.append(
        {
            "name": name,
            "command": f"gdt.{command}_characteristic@1",
            "principal": who,
            "dry_run": False,
            "params": deepcopy(params),
            "error": error,
        }
    )


def refused_edit(name, char, fields, error, who="human"):
    refused(name, "edit", {"char": char, "set": [{"path": p, "value": v} for p, v in fields]}, error, who)


def main():
    create("dry_run", "plan-1", POSITION, dry_run=True)
    pos = create("position_mmc", "plan-1", POSITION)

    c = deepcopy(POSITION)
    c["fcf"]["segments"][0]["tolerance"]["text"] = "0.10"
    edit("tolerance_dry_run", pos, [("fcf/segments/0/tolerance", mm("0.10"))], c, dry_run=True)
    edit("tolerance", pos, [("fcf/segments/0/tolerance", mm("0.10"))], c)

    lower = {"tolerance": mm("0.05"), "zone_shape": ROUND, "material": "MAXIMUM", "datums": DATUMS[:1]}
    c["fcf"]["segments"].append(deepcopy(lower))
    c["definition"]["designator"] = "12.1"
    edit("add_segment", pos, [("fcf/segments/1", lower), ("definition/designator", "12.1")], c)

    # The second of three datums goes; the third takes its place in the list.
    del c["fcf"]["segments"][0]["datums"][1]
    c["fcf"]["segments"][0]["datums"][1]["precedence"]["known"] = "SECONDARY"
    del c["definition"]["name"]
    edit(
        "remove_datum_and_name",
        pos,
        [
            ("fcf/segments/0/datums/1", None),
            ("fcf/segments/0/datums/1/precedence/known", "SECONDARY"),
            ("definition/name", None),
        ],
        c,
    )
    # A list that loses its last entry is gone.
    del c["ext_attrs"]
    edit("remove_last_attribute", pos, [("ext_attrs/0", None)], c)

    dia = create("diameter_without_default", "plan-2", DIAMETER)
    d = deepcopy(DIAMETER)
    d["kind"]["qif"] = "Width"
    d["dimension"]["limits"] = {"linear": {"max": mm("12.1"), "min": mm("11.9"), "as_limits": True}}
    d["item"] = {"designator": "7"}
    edit(
        "kind_limits_and_item",
        dia.upper(),
        [
            ("kind", {"qif": "Width"}),
            ("dimension/limits/linear/max", mm("12.1")),
            ("dimension/limits/linear/min", mm("11.9")),
            ("dimension/limits/linear/as_limits", True),
            ("item", {"designator": "7"}),
        ],
        d,
    )
    edit("same_id_has_no_effect", dia, [("id", dia.upper()), ("item/designator", "7")], d)
    create("extension", "plan-2", POINT)

    kept = create("imported_qpid", "plan-1", DIAMETER, qpid=IMPORTED)
    refused("qpid_taken", "create", {"plan": "plan-1", "characteristic": DIAMETER, "qpid": kept}, "id_collision")
    refused("bad_qpid", "create", {"plan": "plan-1", "characteristic": DIAMETER, "qpid": "12"}, "malformed_qpid")

    # An agent and a person change the same characteristic (D-105): each finds what the other left.
    c["definition"]["description"] = "Seen from side B.\nCheck the datum."
    edit("agent_edit", pos, [("definition/description", "Seen from side B.\nCheck the datum.")], c, who="agent")
    second = c["fcf"]["segments"].pop()
    edit("agent_removes_a_segment", pos, [("fcf/segments/1", None)], c, who="agent")
    c["definition"]["free_state"] = True
    c["fcf"]["segments"].append(second)
    edit("human_puts_it_back", pos, [("fcf/segments/1", second), ("definition/free_state", True)], c)
    mine = create("agent_create", "plan-1", DIAMETER, who="agent")
    m = {**deepcopy(DIAMETER), "item": {"designator": "1"}}
    edit("human_edits_what_an_agent_created", mine, [("item", {"designator": "1"})], m)

    five = deepcopy(POSITION)
    five["fcf"]["segments"] = [deepcopy(lower) for _ in range(5)]
    refused("five_segments", "create", {"plan": "plan-1", "characteristic": five}, "invalid_fcf")
    no_limits = {k: v for k, v in DIAMETER.items() if k != "dimension"}
    refused("no_limits", "create", {"plan": "plan-1", "characteristic": no_limits}, "invalid_characteristic")
    swapped = deepcopy(DIAMETER)
    swapped["dimension"]["limits"]["linear"].update(max=mm("0"), min=mm("0.018"))
    refused("lower_limit_above_upper", "create", {"plan": "plan-1", "characteristic": swapped}, "invalid_characteristic")
    with_id = {**DIAMETER, "id": kept}
    refused("id_in_input", "create", {"plan": "plan-1", "characteristic": with_id}, "invalid_characteristic")
    refused("no_such_plan", "create", {"plan": "plan-9", "characteristic": DIAMETER}, "plan_not_found")
    refused("bad_plan_id", "create", {"plan": "", "characteristic": DIAMETER}, "bad_request")
    refused("unknown_parameter", "create", {"plan": "plan-1", "characteristic": DIAMETER, "x": 1}, "bad_request")

    nobody = "00000000-0000-7000-8000-000000000001"
    refused_edit("no_such_characteristic", nobody, [("item", {"designator": "1"})], "not_found")
    refused_edit("bad_char_id", "flat-1", [("item", {"designator": "1"})], "bad_request")
    refused_edit("new_id", pos, [("id", nobody)], "identity_immutable")
    refused_edit("id_removed", pos, [("id", None)], "malformed_qpid")
    refused_edit("misspelt_field", pos, [("fcf/segments/0/toleranse", mm("0.1"))], "unknown_field")
    refused_edit("field_of_no_list", pos, [("fcf/segments/first", lower)], "unknown_field")
    refused_edit("index_with_zero", pos, [("fcf/segments/00", lower)], "unknown_field")
    refused_edit("below_a_text", pos, [("definition/designator/x", "1")], "unknown_field")
    refused_edit("nothing_to_remove", pos, [("definition/name", None)], "field_absent")
    refused_edit("no_frame_there", dia, [("fcf/segments/0/tolerance", mm("0.1"))], "field_absent")
    refused_edit("gap_in_list", pos, [("fcf/segments/3", lower)], "field_absent")
    refused_edit("kind_alone", pos, [("kind", {"qif": "Flatness"})], "invalid_characteristic")
    refused_edit("lower_limit_raised", dia, [("dimension/limits/linear/min", mm("12.2"))], "invalid_characteristic")
    refused_edit("frame_removed", pos, [("fcf", None)], "invalid_characteristic")
    refused_edit("last_segment_removed", pos, [("fcf/segments/1", None), ("fcf/segments/0", None)], "invalid_fcf")
    refused_edit("fields_after_a_bad_one", pos, [("item", {"name": "x"}), ("item/x", 1)], "unknown_field")
    refused_edit("repeated_path", pos, [("item", {"name": "x"}), ("item", {"name": "y"})], "bad_request")
    refused_edit("no_fields", pos, [], "bad_request")
    many = [(f"fcf/segments/{i}", lower) for i in range(65)]
    refused_edit("too_many_fields", pos, many, "bad_request")

    start = {"clock_ms": str(CLOCK_MS), "seed": str(SEED), "plans": ["plan-1", "plan-2"], "steps": steps}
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
