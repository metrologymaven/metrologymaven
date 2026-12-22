"""The invented mapping table and datasheet of UNC.INST.MPE.DERIVE, and what they give.

Standard library only. The table, its symbols, clauses and values are made up and stand for no
standard and no instrument (CC-BY-4.0). Expected standard uncertainties are computed with 60 digits
from the decimal text of the datasheet, so they share neither a formula nor a rounding with the crate.

    python3 fixtures/unc/inst/mpe/make_fixtures.py [--check]
"""

import copy
import json
import struct
import sys
from decimal import Decimal, getcontext
from pathlib import Path

getcontext().prec = 60
HERE = Path(__file__).parent

STALE = []


def put(path, data):
    """Writes a file, or with `--check` compares it."""
    if "--check" not in sys.argv[1:]:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data.encode())
    elif not path.exists() or path.read_bytes() != data.encode():
        STALE.append(str(path.relative_to(HERE)))


def write(name, value):
    put(HERE / name, json.dumps(value, indent=1, sort_keys=True) + "\n")


def hexed(d):
    return "0x" + struct.pack(">d", float(d)).hex()


def applies(kinds, metres):
    return {"task_kinds": kinds, "max_length": {"value": metres, "unit": "m"}}


MAP = {
    "schema": "mpe-map/v1",
    "map_id": "mpe-map/example@1.0.0",
    "standard": {"designator": "EXAMPLE_1", "edition": "2026"},
    "terms": [
        {
            "symbol": "EX_L",
            "clause": "4.1",
            "formula": {"kind": "constant_plus_length", "unit": "um", "length_unit": "mm"},
            "contributor_id": "uc:example-length@1.0.0",
            "distribution": {"kind": "rectangular"},
            "applicability": applies(["length", "size"], "2"),
            "note": "An invented length term. It stands for no term of a real standard.",
        },
        {
            "symbol": "EX_P",
            "clause": "4.2",
            "formula": {"kind": "constant", "unit": "um"},
            "contributor_id": "uc:example-probing@1.0.0",
            "distribution": {"kind": "rectangular"},
            "applicability": applies(["form", "size"], "2"),
        },
    ],
    "review": {"authors": ["example_author"], "reviewers": ["example_reviewer"], "status": "reviewed", "edition_held": True},
}

SHEET = {
    "schema": "mpe-values/v1",
    "model": "im:example-device@1.0.0",
    "device_class": "cmm",
    "source": "Invented datasheet of an invented device, for tests",
    "terms": {
        "EX_L": {"a": "1.5", "unit": "um", "divisor": "333", "length_unit": "mm"},
        "EX_P": {"a": "1.9", "unit": "um"},
    },
}

write("map_example.json", MAP)
write("datasheet_example.json", SHEET)

missing = copy.deepcopy(SHEET)
del missing["terms"]["EX_P"]
write("datasheet_missing.json", missing)

draft = copy.deepcopy(MAP)
draft["map_id"] = "mpe-map/example-draft@1.0.0"
draft["review"] = {"authors": ["example_author"], "reviewers": [], "status": "draft", "edition_held": False}
write("map_draft.json", draft)

prose = copy.deepcopy(MAP)
prose["terms"][0]["note"] = "x" * 300
prose["terms"][1]["symbol"] = "EX P term"
write("map_prose.json", prose)

# Every shape: an angle, a normal distribution, and the smaller of a growing and a constant MPE.
wide = copy.deepcopy(MAP)
wide["map_id"] = "mpe-map/example-wide@1.0.0"
wide["terms"] = [
    {**MAP["terms"][1], "symbol": "EX.A", "formula": {"kind": "constant", "unit": "urad"},
     "distribution": {"kind": "normal_k", "k": "2"}},
    {**MAP["terms"][0], "symbol": "EX_M", "applicability": applies(["length"], "10"),
     "formula": {"kind": "min_of", "of": [
         {"kind": "constant_plus_length", "unit": "um", "length_unit": "m"}, {"kind": "constant", "unit": "um"}]}},
]
write("map_wide.json", wide)
sheet = {**SHEET, "model": "im:example-wide@1.0.0", "max_length": {"value": "1500", "unit": "mm"}}
sheet["terms"] = {
    "EX.A": {"a": "5", "unit": "urad"},
    "EX_M": {"min_of": [
        # 2 um + 4 um for each metre, written in millimetres.
        {"a": "0.002", "unit": "mm", "divisor": "250", "length_unit": "m"}, {"a": "4", "unit": "um"}]},
}
write("datasheet_wide.json", sheet)

SQRT3 = Decimal(3).sqrt()
UM = Decimal("1e-6")


def ex_l(metres):
    return (Decimal("1.5") + Decimal(metres) * 1000 / 333) * UM / SQRT3


def ex_m(metres):
    return min(Decimal(2) + Decimal(metres) / Decimal("0.25"), Decimal(4)) * UM / SQRT3


cases = [
    ["example", "EX_L", m, ex_l(m)] for m in ["0", "0.001", "0.1", "0.3", "0.777", "1", "2"]
] + [
    ["example", "EX_P", "0.3", Decimal("1.9") * UM / SQRT3],
    ["wide", "EX.A", "0.3", Decimal(5) * UM / 2],
] + [["wide", "EX_M", m, ex_m(m)] for m in ["0", "0.3", "0.49", "0.51", "1.5"]]
write("expected.json", {"standard_uncertainty": [
    {"set": s, "symbol": t, "length_m": m, "u_hex": hexed(u), "u_dec": format(u, ".20e")} for s, t, m, u in cases
]})

if STALE:
    sys.exit("stale: " + ", ".join(STALE))
