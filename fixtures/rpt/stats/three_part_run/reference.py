"""Independent digest for the authored three-part data. Only integer observations,
ASCII strings and object keys are used, so sorted compact JSON is canonical.
Run with Python from any working directory. Does not call the crate under test.
"""
import csv
import hashlib
import json
import struct
from pathlib import Path

HERE = Path(__file__).parent


def sha(value):
    wire = json.dumps(value, sort_keys=True, separators=(",", ":")).encode()
    return "sha256:" + hashlib.sha256(wire).hexdigest()


def reference():
    definition = dict(id="019b0000-0000-7000-8000-000000000001", schema=1,
                      name="bore trend", source={"runs": "all"}, chars="all",
                      order="part-sequence",
                      user_exclusions=[dict(record="rec-1-2", reason="fixture moved", by="operator")])
    with (HERE / "values.csv").open(encoding="utf-8", newline="") as source:
        table = sorted(csv.DictReader(source), key=lambda row: int(row["sequence"]))
    cols = []
    for characteristic in sorted({r["char"] for r in table}):
        entries, excluded = [], []
        for r in table:
            if r["char"] != characteristic:
                continue
            if r["outcome"] == "NOT_DECIDABLE" or r["record"] == "rec-1-2":
                why = "NOT_DECIDABLE" if r["outcome"] == "NOT_DECIDABLE" else "USER"
                excluded.append(dict(record=r["record"], reason=why))
            else:
                bits = struct.pack(">d", float(r["value"])).hex()
                entries.append(dict(record=r["record"], piece="P/" + r["run"],
                                    key=[r["sequence"], "0"], value_bits="0x" + bits,
                                    unit="mm", outcome=r["outcome"]))
        cols.append(dict(char=characteristic, kind="length", unit="mm", entries=entries, excluded=excluded))
    return sha(dict(def_digest=sha(definition), chars=cols))


if __name__ == "__main__":
    print(reference())
