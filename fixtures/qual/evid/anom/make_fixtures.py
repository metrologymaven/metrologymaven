#!/usr/bin/env python3
"""Fixtures of spec node QUAL.EVID.ANOM: lists of known anomalies, exports of issues and the
expected `anomalies.json`.

All issues are invented. The expected file is written here from the rules of the spec node with
Python's own JSON writer; no Rust code is run. Its texts are ASCII and its numbers small integers,
for which sorted keys without spaces are the RFC 8785 form.

  python fixtures/qual/evid/anom/make_fixtures.py           # write
  python fixtures/qual/evid/anom/make_fixtures.py --check   # fail if stale
"""

import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
LABEL = "affects-values-of-record"

# number, title, algorithm IDs, versions as written and as read, workaround, day of the review
ENTRIES = [
    (31, "Plane fit drops the last point of a very long list",
     ["fit.plane.mz@1.0.0", "fit.plane.ls@1.0.0"],
     ["0.2.0"], [("0.2.0", "0.2.0")], "Split [the](https://example.org) list, @someone.", "2026-12-01"),
    (7, "Cylinder radius off by 2 nm <img src=x> @someone",
     ["fit.cylinder.ls@1.0.0"],
     ["0.1.0..0.2.1", "0.3.0.."], [("0.1.0", "0.2.1"), ("0.3.0", None)], "none", "2026-12-02"),
    (102, "Roundness of `closed` profiles counts one point twice",
     ["form.roundness.mz@2.1.0"],
     ["0.3.0.."], [("0.3.0", None)], "Leave out the point that closes the profile.", "2026-12-03"),
]


def toml_list(entries):
    out = ['schema = "qual-anomalies/1"\n']
    for n, title, ids, versions, _, workaround, day in entries:
        out.append(
            f"\n[[anomaly]]\nissue = {n}\ntitle = {json.dumps(title)}\nalgorithm_ids = {json.dumps(ids)}\n"
            f"versions = {json.dumps(versions)}\nworkaround = {json.dumps(workaround)}\nreviewed_on = \"{day}\"\n"
        )
    return "".join(out)


def issue(n, title, state="open", labels=(LABEL,)):
    return {"number": n, "state": state, "labels": list(labels), "title": title}


def issues(closed=(), extra=()):
    out = [issue(n, t, "closed" if n in closed else "open", ["bug", LABEL]) for n, t, *_ in ENTRIES]
    out += [issue(5, "Crash on start", labels=["bug"]), issue(6, "Old fault, fixed", state="closed"), *extra]
    return json.dumps(out, indent=1) + "\n"


def expected(closed=()):
    entries = [
        {
            "algorithm_ids": sorted(ids),
            "issue": n,
            "reviewed_on": day,
            "status": "closed_since_review" if n in closed else "open",
            "title": title,
            "versions": [{"from": a, "to": b} for a, b in ranges],
            "workaround": workaround,
        }
        for n, title, ids, _, ranges, workaround, day in sorted(ENTRIES)
    ]
    return json.dumps({"anomalies": entries, "schema": "qual-anomalies/1"}, sort_keys=True, separators=(",", ":"))


def files():
    fourth = issue(44, "Flatness of a tilted plane is too small")
    return {
        "ok/anomalies.toml": toml_list(ENTRIES),
        "ok/issues.json": issues(),
        "ok/expected.json": expected(),
        "unlisted/anomalies.toml": toml_list(ENTRIES),
        "unlisted/issues.json": issues(extra=[fourth]),
        "closed/anomalies.toml": toml_list(ENTRIES),
        "closed/issues.json": issues(closed=(31,)),
        "closed/expected.json": expected(closed=(31,)),
    }


def main():
    check = sys.argv[1:] == ["--check"]
    stale = []
    for name, text in files().items():
        path, data = HERE / name, text.encode("ascii")
        if check:
            if not path.is_file() or path.read_bytes() != data:
                stale.append(name)
        else:
            path.parent.mkdir(exist_ok=True)
            path.write_bytes(data)
    if stale:
        sys.exit("stale: " + ", ".join(stale))
    print("ok" if check else "written")


if __name__ == "__main__":
    main()
