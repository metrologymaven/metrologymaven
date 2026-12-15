"""Independent RPT.STATS.TREND.BUILD oracle. Synthetic data, CC-BY-4.0.

Run with Python 3.11+ to print the SHA-256 of the three-part control example
and the expected 50-part histogram. The journal decision on the second C3
record is NONCONFORMS for this scenario. The shared data remain unchanged.
"""

import csv
import hashlib
import json
import struct
import tomllib
from pathlib import Path

HERE = Path(__file__).parent


def digest(value):
    # Our only JSON numbers are integers. All strings and keys are ASCII.
    data = json.dumps(value, sort_keys=True, separators=(",", ":")).encode()
    return "sha256:" + hashlib.sha256(data).hexdigest()


def bits(n):
    return "0x" + struct.pack(">d", float(n)).hex()


def trend():
    definition = dict(id="019b0000-0000-7000-8000-000000000001", schema=1, name="bore trend",
                      source={"runs": "all"}, chars="all", order="part-sequence", user_exclusions=[])
    with (HERE.parent / "three_part_run" / "values.csv").open(encoding="utf8", newline="") as f:
        records = sorted(csv.DictReader(f), key=lambda r: int(r["sequence"]))
    columns = []
    points = []
    for char in sorted({r["char"] for r in records}):
        entries, excluded = [], []
        for r in (r for r in records if r["char"] == char):
            rid = r["record"]
            decision = "NONCONFORMS" if rid == "rec-2-3" else r["outcome"]
            if decision == "NOT_DECIDABLE":
                excluded.append(dict(record=rid, reason=decision))
                continue
            entries.append(dict(record=rid, piece="P/" + r["run"], key=[r["sequence"], "0"],
                                value_bits=bits(r["value"]), unit="mm", outcome=decision))
            if char == "C3":
                markers = [{"kind": "OUT_OF_TOLERANCE"}] if decision == "NONCONFORMS" else []
                points.append(dict(x=bits(len(points) + 1), x_label=r["sequence"], y=bits(r["value"]),
                                   piece="1:P:" + r["run"], record=rid, markers=markers))
        columns.append(dict(char=char, kind="length", unit="mm", entries=entries, excluded=excluded))
    dataset = digest(dict(def_digest=digest(definition), chars=columns))
    manifest = tomllib.loads((HERE.parents[3] / "Cargo.toml").read_text(encoding="utf8"))
    version = manifest["workspace"]["package"]["version"]
    lines = [dict(kind=k, unit="mm", value=bits(v)) for k, v in [("NOMINAL", 32), ("LSL", 28), ("USL", 36)]]
    return dict(contract=dict(major=1, minor=0), kind="TREND", status="OK",
                x=dict(kind="ORDINAL", label_key="stats.part_sequence"),
                y=dict(kind="QUANTITY", quantity="LENGTH", unit="mm", label_key="stats.value"),
                points=points, ref_lines=lines,
                provenance=dict(dataset_digest=dataset, algorithm="stats.trend.series@1.0.0",
                                kernel_version=version, constants=[], unverified=[], excluded=[]))


def draw(index):
    # Philox4x32-10 from Salmon et al. (2011), seed 7, stream zero.
    mask = (1 << 32) - 1
    a, b, c, d = index, 0, 0, 0
    for step in range(10):
        p, q = a * 0xD2511F53, c * 0xCD9E8D57
        k0 = (7 + step * 0x9E3779B9) & mask
        k1 = (step * 0xBB67AE85) & mask
        a, b, c, d = (q >> 32) ^ b ^ k0, q & mask, (p >> 32) ^ d ^ k1, p & mask
    return ((a | b << 32) >> 11) / 2**53


def histogram():
    xs = [draw(i) for i in range(50)]
    lo, hi = min(xs), max(xs)
    k = (len(xs) - 1).bit_length() + 1
    width = (hi - lo) / k
    ends = [lo + i * width for i in range(k)] + [hi]
    counts = [sum(a <= x < b for x in xs) for a, b in zip(ends, ends[1:])]
    counts[-1] += xs.count(hi)
    return counts


if __name__ == "__main__":
    print(digest(trend()))
    print(histogram())
