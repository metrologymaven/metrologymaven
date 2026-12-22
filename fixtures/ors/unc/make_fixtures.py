#!/usr/bin/env python3
"""Fixtures of UNC.ORS.UNC.HARNESS (standard library only).

- `band_1000.json`: the acceptance band for N = 1000, from exact rational arithmetic.
- `band_qbinom.json` (AC-H3): bands from the binomial quantiles of SciPy and R. It is written by
  `--qbinom`, needs both programs, and names their versions. l = qbinom(0.005) and
  u = qbinom(0.995): the quantile is the smallest x with P(X <= x) >= q.
- `seeds.json`: independent base seeds, SHA-256 of a label and a counter.
- `stub_case.json`: a case of the test-only aim `test.interval_stub`.

CC-BY-4.0. Project-authored.
"""

import hashlib
import json
import math
import subprocess
import sys
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).resolve().parent
P = Fraction(19, 20)
TAIL = Fraction(1, 200)
SIZES = [1000, 2000, 5000, 10000]


def band(n):
    pmf = [math.comb(n, k) * P**k * (1 - P) ** (n - k) for k in range(n + 1)]
    below, low = Fraction(0), 0  # below = P(X < low)
    while below + pmf[low] <= TAIL:
        below += pmf[low]
        low += 1
    above, high = Fraction(0), n  # above = P(X > high)
    while above + pmf[high] <= TAIL:
        above += pmf[high]
        high -= 1
    return low, high


def qbinom():
    import scipy
    from scipy.stats import binom

    code = "cat(R.version$major, R.version$minor, sep='.'); for (n in c(%s)) cat('', qbinom(0.005, n, 0.95), qbinom(0.995, n, 0.95))"
    r = subprocess.run(["Rscript", "-e", code % ",".join(map(str, SIZES))], capture_output=True, text=True, check=True)
    version, *q = r.stdout.split()
    return {
        "p": "0.95",
        "tail": "0.005",
        "r": {"version": version, "bands": [[n, int(q[2 * i]), int(q[2 * i + 1])] for i, n in enumerate(SIZES)]},
        "scipy": {
            "version": scipy.__version__,
            "bands": [[n, int(binom.ppf(0.005, n, 0.95)), int(binom.ppf(0.995, n, 0.95))] for n in SIZES],
        },
    }


def seeds(label, count):
    return [hashlib.sha256(f"{label}:{i}".encode()).hexdigest()[:32] for i in range(count)]


def files():
    low, high = band(1000)
    yield "band_1000.json", {"n": 1000, "low": low, "high": high, "p": "19/20", "tail": "1/200"}
    yield "seeds.json", {
        "coverage_0.95": seeds("ors-unc/h1", 2000),
        "coverage_0.90": seeds("ors-unc/h2-90", 500),
        "coverage_0.92": seeds("ors-unc/h2-92", 500),
    }
    yield "stub_case.json", {
        "schema": "ors-unc-case/v1",
        "case": "ors:unc/interval_stub.001",
        "aim": "test.interval_stub@1",
        "generator": {"id": "test.uniform_error", "params": {"half_width": "0x3ff0000000000000"}},
        "base_seed": hashlib.sha256(b"ors-unc/stub").hexdigest()[:32],
        "model": {"id": "um:interval-stub@1.0.0", "digest": "sha256:" + hashlib.sha256(b"interval-stub").hexdigest()},
        "n": 1000,
        "nightly": False,
        "true_value": {"unit": "si:m", "values": ["0x3f99999999999999"]},
    }


def main():
    if "--qbinom" in sys.argv[1:]:
        (HERE / "band_qbinom.json").write_text(json.dumps(qbinom(), indent=1) + "\n")
        return
    stale = []
    for name, doc in files():
        data = json.dumps(doc, indent=1) + "\n"
        if "--check" in sys.argv[1:]:
            if not (HERE / name).exists() or (HERE / name).read_text() != data:
                stale.append(name)
        else:
            (HERE / name).write_text(data)
    if stale:
        sys.exit("stale: " + ", ".join(stale))


if __name__ == "__main__":
    main()
