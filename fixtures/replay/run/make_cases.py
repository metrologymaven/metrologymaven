#!/usr/bin/env python3
"""Packages for TRUST.REPLAY.RUN (crate fid-vreplay, module run). CC-BY-4.0. Stdlib only; runs no Rust code.

    make_cases.py [--check]

Writes `kernel-run.wasm` (from `kernel-run.wat`), one package per case, and `expect.json`: for every result the outcome,
the reason and the first differing field, labelled here by hand from the rules in spec/trust/replay/run/NODE.md.

The kernel gives its first input back, so a "point set" of these packages is already the output of the algorithm that
reads it. How a real kernel computes is not the subject here; `tests/real_kernel.rs` of the crate runs one.
"""

import hashlib
import json
import sys
from pathlib import Path

# The checks of the other generators refuse files that they did not write.
sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent / "select"), str(HERE.parent / "sandbox")]
import make_cases as sel  # noqa: E402  (journal, kernel manifest and package writers of TRUST.REPLAY.SELECT)
import wat  # noqa: E402

del sys.modules["make_cases"]

WASM = wat.assemble((HERE / "kernel-run.wat").read_text(encoding="utf-8"))
ECHO, ONCE, TRAP, SPIN, FAKE, NAME, RUDE = (
    f"test.run.{k}@1.0.0" for k in ("echo", "once", "trap", "spin", "fake", "name", "rude"))
# In the manifest, but this kernel does not have it.
LOST = "test.run.lost@1.0.0"


class Binary:
    """A member that is not text, for a writer that encodes every member."""

    def __init__(self, data):
        self.data = data

    def encode(self, _):
        return self.data


def manifest():
    doc = json.loads(sel.kernel_manifest([ECHO, ONCE, TRAP, SPIN, FAKE, NAME, RUDE, LOST], name="test-run-kernel"))
    doc["artifacts"] = [{"role": "wasm", "sha256": sel.sha(WASM), "target": "wasm32-wasip1"}]
    return sel.canon(doc)


KERNEL = manifest()
KERNEL_DIGEST = sel.sha(KERNEL.encode())


class Journal(sel.Journal):
    def _add(self, kind, body_key, body, payload, kernel=KERNEL_DIGEST, tamper=None):
        return super()._add(kind, body_key, body, payload, kernel=kernel, tamper=tamper)


def bits(x):
    import struct

    return "0x" + struct.pack(">d", x).hex()


def facts(mm, u=0.002, outcome="CONFORMS", **more):
    """The part of a record that is computed."""
    f = {
        "decision": {"outcome": outcome, "rule": "dr:simple-acceptance@1"},
        "uncertainty": {"class": "UEC-2", "expanded": {"U": bits(u), "k": bits(2.0)}, "method": "LPU", "unit": "mm"},
        "value": {"unit": "mm", "value": bits(mm)},
    }
    f.update(more)
    return {k: v for k, v in f.items() if v is not None}


def output(f):
    return sel.canon({"form": "verify-result@1", **f})


class Case:
    def __init__(self, embed=True):
        self.journal, self.points, self.records, self.embed = Journal(), {}, [], embed
        self.expect = []

    def put(self, name, body):
        d = sel.digest_of(body)
        self.journal.command("io.points.import", [], [], [d], {"source": name}, determinism="N", cls="I1",
                             kernel=KERNEL_DIGEST)
        self.points[d] = body
        return d

    def call(self, algorithm, inputs, out, seed=0):
        return self.journal.command("gdt.fit_circle", [algorithm], inputs, [out], sel.FIT_ARGS, seed=seed,
                                    kernel=KERNEL_DIGEST)

    def record(self, rid, algorithm, entry, inp, f, outcome, reason=None, first=None):
        r = {**sel.record(rid, "POINTS", algorithm, entry, [inp]), **f}
        self.records.append({k: v for k, v in r.items() if k in f or k not in ("value", "uncertainty", "decision")})
        self.expect.append([rid, outcome, reason, first])

    def simple(self, rid, f, outcome="IDENTICAL", reason=None, first=None, algorithm=ECHO, claimed=None, body=None,
               seed=0):
        body = output(f) if body is None else body
        d = self.put(rid, body)
        h = self.call(algorithm, [d], d, seed)
        self.record(rid, algorithm, h, d, f if claimed is None else claimed, outcome, reason, first)
        return d

    def package(self):
        case = {"tier": "points", "journal": self.journal, "points": self.points, "records": self.records,
                "kernel_digest": KERNEL_DIGEST, "kernel_body": KERNEL}

        def edit(contents):
            contents["created_by"] = "fid-vreplay run fixture generator 1"
            if self.embed:
                contents["members"].append({"path": f"kernel/{hashlib.sha256(WASM).hexdigest()}.wasm",
                                            "media_type": "application/wasm", "body": Binary(WASM)})

        return sel.package_bytes(case, edit)


def points(embed=True, tamper=False):
    """Three results, as in the golden package; the second kernel call takes no seed."""
    c = Case(embed)
    same = "IDENTICAL" if embed else "NOT_REPLAYABLE"
    why = None if embed else "NOT_REPLAYABLE:KERNEL_UNAVAILABLE"
    c.simple("hole-1", facts(10.001), same, why)
    if tamper:
        c.simple("hole-2", facts(10.002), "DIVERGENT", "BIT_EXACT", "value", claimed=facts(10.0005))
    else:
        c.simple("hole-2", facts(10.002), same, why, algorithm=ONCE)
    c.simple("hole-3", facts(10.003), same, why)
    return c


def trap():
    """The second call traps; the third takes its output; the fifth takes the output of the first."""
    c = Case()
    a = c.simple("a", facts(1.0))
    trapped = "NOT_REPLAYABLE:SANDBOX_trap"
    b = c.put("b", output(facts(2.0)))
    out = sel.label_digest("output of the call that traps")
    c.record("b", TRAP, c.call(TRAP, [b], out), b, facts(2.0), "NOT_REPLAYABLE", trapped)
    c.record("after-b", ECHO, c.call(ECHO, [out], out), out, facts(2.0), "NOT_REPLAYABLE", trapped)
    c.simple("c", facts(3.0))
    again = c.call(ONCE, [a], a)
    c.record("after-a", ONCE, again, a, facts(1.0), "IDENTICAL")
    # Two inputs; the kernel gives back the first.
    c.record("two", ECHO, c.call(ECHO, [a, b], a), a, facts(1.0), "IDENTICAL")
    return c


def claims():
    """Records that say something else than the recomputation, one part each."""
    c = Case()
    f = facts(5.0)

    def changed(rid, first, claimed, reason="FIELD_CHANGED"):
        c.simple(rid, dict(f, note=rid), "DIVERGENT", reason, first, claimed=claimed)

    changed("unit", "value", dict(f, value={"unit": "in", "value": bits(5.0)}))
    changed("u", "uncertainty.value", facts(5.0, u=0.001), "BIT_EXACT")
    changed("k", "uncertainty.value", dict(f, uncertainty=dict(f["uncertainty"], expanded={"U": bits(0.002), "k": bits(3.0)})))
    changed("method", "uncertainty.value", dict(f, uncertainty=dict(f["uncertainty"], method="MCM")))
    changed("class", "uncertainty.status", dict(f, uncertainty=dict(f["uncertainty"], **{"class": "UEC-3"})))
    changed("verdict", "decision.outcome", facts(5.0, outcome="NONCONFORMS"))
    changed("rule", "decision.rule_id", dict(f, decision={"outcome": "CONFORMS", "rule": "dr:guarded@1"}))
    changed("status", "status", dict(f, status="done"))
    # A record cannot hide a number either.
    changed("no-u", "uncertainty.value", dict(f, uncertainty={"class": "UEC-2", "method": "LPU", "unit": "mm"}))
    changed("other-k-no-u", "uncertainty.value",
            dict(f, uncertainty=dict(f["uncertainty"], expanded={"k": bits(3.0)})))
    changed("no-number", "value", dict(f, value={"unit": "mm"}))
    changed("scale", "value", dict(f, value=dict(f["value"], scale="25.4")))
    changed("limit", "decision.outcome", dict(f, decision=dict(f["decision"], guard_band=bits(0.1))))
    changed("no-value", "value", {k: v for k, v in f.items() if k != "value"})
    # What the recomputation does not have, a record cannot have either.
    bare = facts(6.0, decision=None, uncertainty={"class": "UEC-0"})
    c.simple("no-decision", bare, "DIVERGENT", "FIELD_CHANGED", "decision.outcome", claimed=dict(bare, decision=f["decision"]))
    c.simple("bare", facts(7.0, decision=None, uncertainty={"class": "UEC-0"}))
    # The step gives another output than the journal has, though every compared field is the same.
    d = c.put("journal", output(dict(f, note="journal")))
    c.record("journal", ECHO, c.call(ECHO, [d], sel.label_digest("another output")), d, f, "DIVERGENT", "OUTPUT_CHANGED")
    # What was computed from that output is not what the package says either, although this step repeats.
    after = c.call(ONCE, [sel.label_digest("another output")], d)
    c.record("after", ONCE, after, d, f, "DIVERGENT", "OUTPUT_CHANGED")
    # Nor does a later failure hide it.
    late = c.call(TRAP, [sel.label_digest("another output")], sel.label_digest("nothing"))
    c.record("late", TRAP, late, d, f, "DIVERGENT", "OUTPUT_CHANGED")
    return c


def limits():
    """What this verifier cannot say anything about."""
    c = Case()
    f = facts(5.0)

    def lost(rid, reason, **kw):
        c.simple(rid, f, "NOT_REPLAYABLE", "NOT_REPLAYABLE:" + reason, **kw)

    lost("a-fit", "OUTPUT_NOT_A_RESULT", body='{"algorithm":"fit.circle3.ls@1.0.0","feature":{"kind":"circle3"}}')
    lost("other-form", "OUTPUT_NOT_A_RESULT", body=sel.canon({"form": "verify-result@2", **f}))
    lost("no-json", "OUTPUT_NOT_A_RESULT", body="points\n")
    lost("no-value", "OUTPUT_NOT_A_RESULT", body=output({"decision": f["decision"], "note": "no value"}))
    lost("refused", "KERNEL_unknown_algorithm", algorithm=LOST, body=output(dict(f, note="refused")))
    lost("fake", "KERNEL_ANSWER", algorithm=FAKE, body=output(dict(f, note="fake")))
    lost("name", "KERNEL_ANSWER", algorithm=NAME, body=output(dict(f, note="name")))
    lost("rude", "KERNEL_ANSWER", algorithm=RUDE, body=output(dict(f, note="rude")))
    # Only the seed 0 can stand for none.
    lost("seed", "KERNEL_invalid_params", algorithm=ONCE, body=output(dict(f, note="seed")), seed=7)
    lost("long", "OUTPUT_NOT_A_RESULT", body=output(dict(f, note="x" * 20000)))
    c.simple("good", facts(8.0))
    return c


def spin():
    """The second call never ends."""
    c = Case()
    c.simple("before", facts(1.0))
    c.simple("spin", facts(2.0), "NOT_REPLAYABLE", "NOT_REPLAYABLE:BUDGET", algorithm=SPIN)
    c.simple("after", facts(3.0), "NOT_REPLAYABLE", "NOT_REPLAYABLE:BUDGET")
    return c


CASES = {"points": points(), "no-kernel": points(embed=False), "tampered-value": points(tamper=True), "trap": trap(),
         "claims": claims(), "limits": limits(), "spin": spin()}


def main():
    files = {"kernel-run.wasm": WASM}
    expect = {}
    for name, case in CASES.items():
        files[name + ".zip"] = case.package()
        expect[name] = [dict(zip(("record", "outcome", "reason", "first_diff"), e)) for e in case.expect]
    files["expect.json"] = (json.dumps(expect, indent=1) + "\n").encode()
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
