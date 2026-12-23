#!/usr/bin/env python3
"""Packages for TRUST.REPLAY.VALUE and .RUN (crate fid-vreplay) that name values of a project. CC-BY-4.0. Stdlib only.

    make_cases.py [--check]

Writes one package per case and `expect.json`, labelled here by hand. The journal has a point set and a fitted cylinder,
written from the spec nodes. The kernel (`answer.wasm`) reads nothing and always gives the same answer, the output of
that fit; so these packages show what is said of a value, not how one is calculated. Packages of the application and the
real kernel are in the tests of `fid-compose`.
"""

import json
import struct
import sys
from pathlib import Path

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent / "select"), str(HERE.parent / "sandbox")]
import make_cases as sel  # noqa: E402
import wat  # noqa: E402

del sys.modules["make_cases"]


def canon(v):
    """RFC 8785 for ASCII names and the short decimals used here, which Python writes as the rule asks."""
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


# The writer there knows no fractions.
sel.canon = canon

FIT = "fit.cylinder.ls@1.0.0"
POINTS, ELEMENT, STAGE, OTHER = (f"0190a3b2-0000-7000-8000-00000000000{i}" for i in "1234")


def bits(x):
    return struct.pack(">d", x + 0.0).hex()


FEATURE = {"d": [0, 0, 1], "p": [0.1, 0.05, 0], "r": 0.005}
RESIDUALS = [0.5, -0.5, 0.25]
STATS = {"max": 0.5, "mean": 0.125, "min": -0.5, "n": 3, "rms": 0.375, "std_dev": 0.25}
DIAGNOSTICS = {"cond": 2, "grad_norm": 0, "iterations": 7, "rank": 5, "stop": "gradient"}


def output():
    """`fid_fit::contract::encode` of the values above: fixed order of the members, numbers as bit patterns."""
    vec = lambda v: "[" + ",".join(f'"{bits(x)}"' for x in v) + "]"  # noqa: E731
    f, s, d = FEATURE, STATS, DIAGNOSTICS
    stats = ",".join([f'"n":"{s["n"]}"'] + [f'"{k}":"{bits(s[k])}"' for k in ("rms", "max", "min", "mean", "std_dev")])
    return (f'{{"algorithm":"{FIT}","feature":{{"kind":"cylinder","p":{vec(f["p"])},"d":{vec(f["d"])},'
            f'"r":"{bits(f["r"])}"}},"residuals":{vec(RESIDUALS)},"stats":{{{stats}}},"diagnostics":{{'
            f'"grad_norm":"{bits(d["grad_norm"])}","rank":"{d["rank"]}","cond":"{bits(d["cond"])}",'
            f'"iterations":"{d["iterations"]}","stop":"{d["stop"]}"}},"certificate":null}}').encode()


OUTPUT = output()
ANSWER = sel.canon({"algorithm": FIT, "output": OUTPUT.hex(), "output_digest": sel.sha(OUTPUT)})
WASM = wat.assemble(f"""
(module
  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (memory 2)
  (export "memory" (memory 0))
  (data (i32.const 1024) "{ANSWER.replace(chr(34), chr(92) + chr(34))}")
  (func $start (export "_start")
    i32.const 0
    i32.const 1024
    i32.store
    i32.const 4
    i32.const {len(ANSWER)}
    i32.store
    i32.const 1
    i32.const 0
    i32.const 1
    i32.const 8
    call $fd_write
    drop))
""")


class Binary:
    def __init__(self, data):
        self.data = data

    def encode(self, _):
        return self.data


def manifest():
    doc = json.loads(sel.kernel_manifest([FIT], name="test-answer-kernel"))
    doc["artifacts"] = [{"role": "wasm", "sha256": sel.sha(WASM), "target": "wasm32-wasip1"}]
    return sel.canon(doc)


KERNEL = manifest()
KERNEL_DIGEST = sel.sha(KERNEL.encode())


class Journal(sel.Journal):
    def _add(self, kind, body_key, body, payload, kernel=KERNEL_DIGEST, tamper=None):
        return super()._add(kind, body_key, body, payload, kernel=kernel, tamper=tamper)

    def step(self, cid, event, body, kernel, after=()):
        salt = sel.salt(f"events {len(self.lines)}")
        events = [{"body": b, "type": t} for t, b in [(event, body), *after]]
        command = {"id": cid, "major": 1, "class": "W1", "determinism": "D0", "seed": "0",
                   "args_commit": sel.label_digest("args"), "events_commit": sel.commitment(salt, events),
                   "inputs": [], "outputs": [], "algorithms": []}
        return self._add("command", "command", command, {"events": events, "salts": {"events": salt}}, kernel=kernel)


def digest(v):
    return sel.sha(sel.cbytes(v))


def set_slot(j, kernel):
    return j.step("test.set_slot", "ElementSlotSet",
                  {"digest": digest(None), "element": ELEMENT, "stage": STAGE, "state": "current"}, kernel)


def edited(edit):
    """A later value, and then `edit` of the line with it: its header stays as it is, so the chain does too."""
    def later(j, kernel, _):
        set_slot(j, kernel)
        line = json.loads(j.lines[-1])
        edit(line)
        j.lines[-1] = canon(line)
    return later


def no_payload(line):
    del line["payload"]


def other_salt(line):
    line["payload"]["salts"]["events"] = sel.salt("another one")


def fitted_again(j, kernel, body):
    j.step("test.fit_again", "FeatureFitted", dict(body, digest=digest(None), value=None), kernel)


def run_opened(j, kernel, _):
    j.step("test.open_stage", "RunStageOpened", {"adopts": None, "id": STAGE, "label": "a", "run": OTHER, "serial": None,
                                                 "shared": [{"digest": digest(None), "element": ELEMENT}]}, kernel)


def renamed(j, kernel, _):
    j.step("test.rename", "Renamed", {"id": ELEMENT, "name": "Bore 2"}, kernel)


def case(kernel=KERNEL_DIGEST, named=KERNEL_DIGEST, change=None, records=(), later=None, between=None, together=False):
    """`kernel` is in the entries and `named` in the package. `change` edits the value before the digests are made.
    `later(journal, kernel, body of the fit)` adds what comes after the value, `between` what comes before it, and with
    `together` the entry of the value sets another one right after it."""
    j = Journal()
    points = {"frame": OTHER, "kind": "point_set", "points": [[0.105, 0.05, 0], [0.1, 0.055, 0], [0.095, 0.05, 0.004]]}
    j.step("geo.create_point_set", "PointSetCreated",
           {"digest": digest(points), "id": POINTS, "name": "p", "parent": OTHER, "stage": STAGE, "value": points}, kernel)
    params = {
        "constraints": {}, "method": "ls", "weights": "uniform",
        "nlls": {"cond_limit": 1000, "lm_tau": 0.001, "max_iter": 200, "method": "levenberg_marquardt",
                 "rank_tol": 0.001, "tol_cost": 0.001, "tol_grad": 0.001, "tol_step": 0.001},
        "thresholds": {"cond_max": 1000, "eig_ratio_max": 0.9, "min_coverage": 0.3, "planarity_ratio_min": 10,
                       "rank_tol": 0.001}}
    value = {"algorithm": FIT, "certificate": None, "diagnostics": dict(DIAGNOSTICS),
             "feature": {"kind": "cylinder", **FEATURE}, "input": {"digest": digest(points), "element": POINTS},
             "output_digest": sel.sha(OUTPUT), "params": params, "params_digest": digest(params),
             "residuals": list(RESIDUALS), "seed": 0, "stats": dict(STATS)}
    if change:
        change(value)
    d = digest(value)
    if between:
        other = {"frame": OTHER, "kind": "point_set", "points": [[1, 1, 1]]}
        j.step("geo.create_point_set", "PointSetCreated", {"digest": digest(other), "id": POINTS, "name": "p",
                                                           "parent": OTHER, "stage": OTHER, "value": other}, kernel)
    fitted = {"digest": d, "id": ELEMENT, "name": "Bore", "parent": OTHER, "stage": STAGE, "value": value}
    after = [("ElementSlotSet", {"digest": digest(None), "element": ELEMENT, "stage": STAGE, "state": "current"})]
    entry = j.step("fit.ls_cylinder", "FeatureFitted", fitted, kernel, after if together else ())
    if later:
        later(j, kernel, fitted)
    rows = [{"digest": d, "element": ELEMENT, "entry": entry, "stage": STAGE}]

    def edit(contents):
        contents["created_by"] = "fid-vreplay value fixture generator 1"
        contents["members"].append({"path": "results/values.json", "media_type": "application/json",
                                    "body": sel.canon(rows)})
        if named == KERNEL_DIGEST:
            contents["members"].append({"path": f"kernel/{sel.sha(WASM)[7:]}.wasm", "media_type": "application/wasm",
                                        "body": Binary(WASM)})

    return sel.package_bytes({"tier": "points", "journal": j, "points": {}, "records": list(records),
                              "kernel_digest": named, "kernel_body": KERNEL if named == KERNEL_DIGEST else None}, edit)


def radius(value):
    value["feature"]["r"] = 0.0051


def newer(value):
    value["zeta"] = 1


NONE, ANOTHER = sel.NO_KERNEL, sel.OTHER_KERNEL_DIGEST
# name: package, outcome of the package, of the value, its reason, its first difference; the last three with the kernel
# given by hand, where the package always is NOT_REPLAYABLE.
CASES = {
    "same": (case(), "IDENTICAL", "IDENTICAL", None, None),
    "changed": (case(change=radius), "DIVERGENT", "DIVERGENT", None, "feature.r"),
    "later": (case(later=lambda j, k, _: set_slot(j, k)), "DIVERGENT", "DIVERGENT", None, None),
    "later-fitted": (case(later=fitted_again), "DIVERGENT", "DIVERGENT", None, None),
    "later-run-stage": (case(later=run_opened), "DIVERGENT", "DIVERGENT", None, None),
    "later-together": (case(together=True), "DIVERGENT", "DIVERGENT", None, None),
    "later-removed": (case(later=edited(no_payload)), "NOT_REPLAYABLE", "NOT_REPLAYABLE", "LATER_STEPS_UNREAD", None),
    "later-salted": (case(later=edited(other_salt)), "NOT_REPLAYABLE", "NOT_REPLAYABLE", "LATER_STEPS_CHANGED", None),
    "later-renamed": (case(later=renamed), "IDENTICAL", "IDENTICAL", None, None),
    "other-points": (case(between=True), "IDENTICAL", "IDENTICAL", None, None),
    "newer": (case(change=newer), "NOT_REPLAYABLE", "NOT_REPLAYABLE", "NEWER_FORM", None),
    "with-record": (case(records=[sel.record("hole-1", "POINTS", FIT, sel.label_digest("entry"))]),
                    "NOT_REPLAYABLE", "IDENTICAL", None, None),
    "unnamed": (case(kernel=NONE, named=NONE), "NOT_REPLAYABLE", "NOT_REPLAYABLE", "KERNEL_UNNAMED", None),
    "unnamed-changed": (case(kernel=NONE, named=NONE, change=radius), "NOT_REPLAYABLE", "NOT_REPLAYABLE",
                        "KERNEL_UNNAMED", None),
    "another-kernel": (case(kernel=ANOTHER), "NOT_REPLAYABLE", "NOT_REPLAYABLE", "KERNEL_UNAVAILABLE", None),
}
TRIAL = {"same": ("IDENTICAL", None), "changed": ("DIVERGENT", "feature.r"), "unnamed": ("IDENTICAL", None),
         "unnamed-changed": ("DIVERGENT", "feature.r"), "another-kernel": ("IDENTICAL", None)}


def main():
    files = {name + ".zip": c[0] for name, c in CASES.items()}
    files["answer.wasm"] = WASM
    keys = ("package", "value", "reason", "first_diff")
    expect = {name: dict(zip(keys, c[1:])) for name, c in CASES.items()}
    for name, trial in TRIAL.items():
        expect[name]["trial"] = list(trial)
    files["expect.json"] = (json.dumps(expect, indent=1, sort_keys=True) + "\n").encode()
    stale = []
    for name, data in files.items():
        path = HERE / name
        if "--check" not in sys.argv[1:]:
            path.write_bytes(data)
        elif not path.exists() or path.read_bytes() != data:
            stale.append(name)
    if stale:
        sys.exit("out of date: " + ", ".join(stale))


if __name__ == "__main__":
    main()
