#!/usr/bin/env python3
"""Synthetic HAL.IDL.CNC.TACT point fixtures (project-authored, CC-BY-4.0).

Recreate here with make_fixtures.py, or pass --check for a byte comparison.
Directions are checked independently using exact rational arithmetic on the
wire components. No device data or values of record are used.
"""

import argparse
from fractions import Fraction
import json
from pathlib import Path
import struct
import uuid


def bits(value):
    return "0x" + struct.pack(">d", value).hex()


def length(value):
    return {"unit": "m", "value": bits(value)}


def direction(values, valid):
    squared = sum(Fraction(v) ** 2 for v in values)
    if (abs(squared - 1) <= Fraction(16, 2**52)) != valid:
        raise ValueError(values)
    return [bits(v) for v in values]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    point = {
        "schema": "probe-point/1",
        "frame": {
            "id": str(uuid.uuid5(uuid.NAMESPACE_DNS, "tactile-machine.invalid")),
            "kind": "machine",
        },
        "position": [length(0.002), length(-0.015), length(0.01)],
        "direction": direction([0.6, 0.8, 0.0], True),
        "tip_id": "synthetic-ball-01",
        "tip_radius": length(0.001),
        "t_dev": "510",
        "t_host": "9007199254740993",
        "quality": bits(0.875),
        "compensated": False,
    }
    cases = {
        "point_ok.json": point,
        "point_direction.json": dict(point, direction=direction([1.0, 0.0, 1e-6], False)),
        "point_radius.json": dict(point, tip_radius=length(0.0)),
    }
    for name, record in cases.items():
        path = Path(__file__).with_name(name)
        data = json.dumps(record, sort_keys=True, separators=(",", ":")).encode("ascii")
        if args.check:
            if path.read_bytes() != data:
                raise SystemExit(f"fixture mismatch: {name}")
        else:
            path.write_bytes(data)


if __name__ == "__main__":
    main()
