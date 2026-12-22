#!/usr/bin/env python3
"""Fifty invented parts and what their statistics are, worked with 60 decimal digits from the definitions.

It uses no code of this repository. The three factors are those of the table `spc.constants.normal@1.0.0` for
two values: d2 = 1.128, E2 = 2.660 and D4 = 3.269. Run it in this folder to write the files again.
"""
import json
import random
from datetime import datetime, timedelta, timezone
from decimal import Decimal, getcontext

getcontext().prec = 60
D2, E2, D4 = Decimal("1.128"), Decimal("2.660"), Decimal("3.269")
rng = random.Random(50)
zone = timezone(timedelta(hours=1))
start = datetime(2026, 11, 30, 8, 0, tzinfo=zone)

chars = {
    "Bore": {"nominal": "25.000", "lower": "24.980", "upper": "25.020", "centre": 25.002, "spread": 0.0035},
    "Flatness": {"nominal": "", "lower": "", "upper": "0.030", "centre": 0.014, "spread": 0.003},
}
values = {name: [Decimal(f"{rng.gauss(c['centre'], c['spread']):.3f}") for _ in range(50)] for name, c in chars.items()}

rows = ["part;char;nominal;lower;upper;value;unit;time"]
for i in range(50):
    at = (start + timedelta(minutes=4 * i)).isoformat()
    for name, c in chars.items():
        rows.append(f"P{i + 1:02};{name};{c['nominal']};{c['lower']};{c['upper']};{values[name][i]};mm;{at}")
open("parts.csv", "w", newline="\n").write("\n".join(rows) + "\n")

expected = {}
for name, x in values.items():
    n = len(x)
    lower, upper = (Decimal(chars[name][k]) if chars[name][k] else None for k in ("lower", "upper"))
    mean = sum(x) / n
    sd = (sum((v - mean) ** 2 for v in x) / (n - 1)).sqrt()
    ranges = [abs(b - a) for a, b in zip(x, x[1:])]
    mr = sum(ranges) / len(ranges)

    def indices(s):
        sides = [(upper - mean) / (3 * s)] + ([(mean - lower) / (3 * s)] if lower is not None else [])
        return (upper - lower) / (6 * s) if lower is not None else None, min(sides)

    (pp, ppk), (cp, cpk) = indices(sd), indices(mr / D2)
    line = {"lcl": mean - E2 * mr, "ucl": mean + E2 * mr}
    beyond = [i + 1 for i, v in enumerate(x) if not line["lcl"] <= v <= line["ucl"]]
    beyond_mr = [i + 2 for i, v in enumerate(ranges) if v > D4 * mr]
    numbers = {"mean": mean, "min": min(x), "max": max(x), "std_dev": sd, "pp": pp, "ppk": ppk, "cp": cp, "cpk": cpk,
               "mr_mean": mr, "mr_ucl": D4 * mr, **line}
    expected[name] = {k: None if v is None else f"{v:.18f}" for k, v in numbers.items()}
    expected[name] |= {"n": n, "beyond": beyond, "beyond_mr": beyond_mr}
open("expected.json", "w", newline="\n").write(json.dumps(expected, indent=1) + "\n")

columns = {"part_id": "part", "characteristic_id": "char", "nominal": "nominal", "lower_limit": "lower",
           "upper_limit": "upper", "actual": "value", "unit": "unit", "timestamp_text": "time"}
needed = ("part_id", "characteristic_id", "actual", "unit")
dialect = {"delimiter": "semicolon", "decimal_mark": ".", "header": True, "quote": "rfc4180", "encoding": "utf-8",
           "line_ending": "lf"}
colmap = {"schema": "colmap@1", "id": "example.fifty_parts", "version": "1.0.0", "layout": "long", "dialect": dialect,
          "columns": [{"field": f, "header": h, "required": f in needed} for f, h in columns.items()]}
open("map.json", "w", newline="\n").write(json.dumps(colmap, indent=1) + "\n")
