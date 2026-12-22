#!/usr/bin/env python3
"""Independent reference for RPT.STATS.DESC (mean and sample standard deviation), stdlib only.

Writes fixtures/rpt/stats/summary_cases.json (CC-BY-4.0 project data, invented inputs, D-038).
Nothing here is produced by running the Rust crate `fid-stats`.

The inputs come from a small integer recurrence, so they are nobody's measurements. The NIST
univariate datasets that AC-1 names are not redistributed (D-038): `nist_strd_univariate_local`
in crates/fid-stats/tests/summary.rs reads a local copy.

The reference is exact in the values that the kernel receives. Every input is first rounded to
IEEE 754 binary64 and written as its 16 hex digits. The mean and the sum of squared deviations of
these binary64 values are then exact rationals (`fractions.Fraction`), and only the last steps, the
division and the square root (`decimal` with 80 digits), round. References have 40 digits.

    python fixtures/rpt/stats/make_summary_cases.py [--check]
"""
import argparse
import json
import struct
from decimal import Decimal, getcontext
from fractions import Fraction
from pathlib import Path

OUT = Path(__file__).resolve().parent / "summary_cases.json"
getcontext().prec = 80


def draws(seed, n, limit):
    """n integers below `limit` from a 64-bit linear congruential recurrence, high bits only."""
    out = []
    for _ in range(n):
        seed = (seed * 6364136223846793005 + 1442695040888963407) % 2**64
        out.append((seed >> 33) % limit)
    return out


def cases():
    """(name, difficulty, values). `offset` cases lose most digits in x - mean."""
    yield "digits", "lower", [float(d) for d in draws(1, 1200, 10)]
    yield "signed_integers", "lower", [float(d - 700) for d in draws(2, 200, 1100)]
    yield "bore_diameters_mm", "lower", [float(Fraction(24_990_000 + d, 10**6)) for d in draws(3, 400, 20_000)]
    yield "three_large_integers", "lower", [20000004.0, 20000006.0, 20000005.0]
    yield "small_offset", "average", [3.4] + [3.3 if i % 2 else 3.5 for i in range(600)]
    yield "medium_offset", "average", [2000003.4] + [2000003.3 if i % 2 else 2000003.5 for i in range(600)]
    yield "large_offset", "higher", [30000003.4] + [30000003.3 if i % 2 else 30000003.5 for i in range(600)]
    yield "wide_range", "higher", [float(d) * 10.0 ** (e - 6) for d, e in zip(draws(4, 300, 997), draws(5, 300, 13))]


def decimal(value):
    return Decimal(value.numerator) / Decimal(value.denominator)


def digits(value):
    return format(value, ".40g")


def document():
    rows = []
    for name, difficulty, values in cases():
        exact = [Fraction(v) for v in values]
        mean = sum(exact) / len(exact)
        variance = sum((x - mean) ** 2 for x in exact) / (len(exact) - 1)
        rows.append(
            {
                "name": name,
                "difficulty": difficulty,
                "mean": digits(decimal(mean)),
                "std_dev": digits(decimal(variance).sqrt()),
                "values": [struct.pack(">d", v).hex() for v in values],
            }
        )
    head = {
        "description": "Project-authored inputs for RPT.STATS.DESC with exact references. Values are IEEE 754 bits.",
        "generator": "fixtures/rpt/stats/make_summary_cases.py",
        "license": "CC-BY-4.0",
        "cases": rows,
    }
    return json.dumps(head, indent=1) + "\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    text = document()
    if parser.parse_args().check:
        if OUT.read_text(encoding="utf-8") != text:
            raise SystemExit(f"stale fixture {OUT}")
        print("summary_cases.json: ok")
    else:
        OUT.write_text(text, encoding="utf-8", newline="\n")
