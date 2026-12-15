"""Independent reference for the verification report (spec node TRUST.VERIFY.REPORT).

    python fixtures/verify/report/make_fixtures.py           write the files
    python fixtures/verify/report/make_fixtures.py --check   compare with the committed files

Applies the rules of the spec node to synthetic section results and writes, beside this script:
  sections.json   the section results, in the form the report holds them
  combos.tsv      combinations of them: options, verdict, exit code, and the SHA-256 of the
                  canonical report, a newline and the summary
  <name>.json, <name>.txt   report and summary of a few combinations, to read

Every report made here is validated against schema/verify-report-1.json, which the Rust tests
compare with the schema of the Rust types. Uses no project code. CC-BY-4.0.
"""

import hashlib
import itertools
import json
import os
import sys

import jsonschema

HERE = os.path.dirname(os.path.abspath(__file__))
SCHEMA = os.path.join(HERE, "..", "..", "..", "schema", "verify-report-1.json")
VERSION = "0.0.0-test"  # the Rust test puts this in place of the crate version

TIME = "signing time is signer-asserted"
UNSIGNED = "unsigned package"
NOT_REQUESTED = "replay was not requested: the results were not computed again"
NO_POINTS = "the package holds no points: the results cannot be computed again"
NO_REPLAY = "this verifier cannot replay: the results were not computed again"
TEST_TABLE = "replay used a REP-1 table that is not the released one"

HEX = {c: c * 64 for c in "0123456789abcdef"}
EVIL = "a\nPASS (exit code 0)\x1b[2J\u202e\"\\\u00e9"  # a fake line, a terminal code, a bidi mark


# ------------------------------------------------------------------ section results

def package(tier, states, names=None):
    names = names or ["points/p%d.bin" % i for i in range(len(states))]
    members = [{"path": n, "media_type": "application/octet-stream", "length": str(100 + i),
                "sha256": HEX["%x" % (i % 16)], "status": s} for i, (n, s) in enumerate(zip(names, states))]
    return {"format_version": "1.0.0", "evidence_tier": tier, "profile_digest": "sha256:" + HEX["a"],
            "members": members, "signature_count": 1}


PACKAGES = {
    "points": package("points", ["ok"] * 3),
    "results": package("results", ["ok"]),
    "features": package("features", ["ok"] * 2),
    "changed": package("points", ["ok", "digest_mismatch", "ok"]),
    "limit": package("points", ["limit"]),
    "broken": package("results", ["malformed", "ok"]),
    "unreadable": package("points", ["digest_mismatch", "io"]),
    "hostile": package("points", ["digest_mismatch"] * 12, [EVIL + str(i) for i in range(12)]),
}


def signature(i, status, envelope=None, label="Test key", detail=None, notes=()):
    s = {"index": i, "envelope": envelope or "signatures/s%d.dsse.json" % i, "claimed_keyid": "k%d" % i,
         "status": status, "notes": list(notes), "claimed_signed_at": "2026-01-02T03:04:05Z",
         "claimed_meaning_code": "approved"}
    if label is not None:
        s.update(fingerprint=HEX["%x" % (i % 16)], key_label=label)
    if detail:
        s["detail"] = detail
    return s


def signatures(*sigs):
    return {"package_status": "SIGNED" if sigs else "UNSIGNED", "statement_sha256": HEX["b"], "signatures": list(sigs)}


OK = "VALID_TRUSTED"
SIGNATURES = {
    "trusted": signatures(signature(0, OK)),
    "two": signatures(signature(0, OK), signature(1, OK, notes=["revoked_after_signing"])),
    "untrusted": signatures(signature(0, OK), signature(1, "VALID_UNTRUSTED", detail="not_in_trust_root")),
    "revoked": signatures(signature(0, "REVOKED", detail="revoked")),
    "expired": signatures(signature(0, "EXPIRED", detail="expired"), signature(1, OK)),
    "unknown": signatures(signature(0, "UNKNOWN_KEY", label=None, detail="no_listed_key_verifies")),
    "invalid": signatures(*[signature(i, OK) for i in range(12)], signature(12, "INVALID", label=None)),
    "none": signatures(),
    "hostile": signatures(signature(0, "INVALID", envelope="signatures/" + EVIL * 9, label=EVIL)),
}


def link(i, status="LINKED", reason=None, rid=None):
    r = {"record_id": rid or "rec-%d" % i, "status": status}
    if status != "UNLINKED":
        r["entry_index"] = i
    if reason:
        r["reason"] = reason
    return r


def checkpoint(status="MATCH", sigs=()):
    c = {"path": "journal/checkpoints/7.json", "index": "7", "stream": "s", "head_sha256": "sha256:" + HEX["c"],
         "status": status, "signatures": [
             {"claimed_keyid": "", "status": s, "notes": [], "claimed_signed_at": "2026-01-02T03:04:05Z"} for s in sigs]}
    if sigs:
        c["signature"] = c["signatures"][0]
    if status != "MATCH":
        c["detail"] = "head differs"
    return c


def chain(links, verdict="VALID", findings=(), checkpoints=(), entries=12, listed=True):
    def ids(status):
        return [l["record_id"] for l in links if l["status"] == status and listed]
    return {"verdict": verdict, "entries_verified": entries, "findings": list(findings),
            "checkpoints": list(checkpoints), "links": links, "unlinked": ids("UNLINKED"), "mislinked": ids("MISLINKED")}


CHAINS = {
    "valid": chain([link(i) for i in range(3)]),
    "broken": chain([link(0)], "BROKEN", [{"index": 1, "kind": "HASH_MISMATCH", "detail": "expected x"}], entries=1),
    "unlinked": chain([link(0), link(1, "UNLINKED", rid=EVIL)]),
    "mislinked": chain([link(0, "MISLINKED", "algorithm_mismatch"), link(1)]),
    "many": chain([link(i, "UNLINKED") for i in range(13)]),
    # A link that the two ID lists do not mention: the links themselves count.
    "unlisted": chain([link(0, "UNLINKED")], listed=False),
    "checkpoints": chain([link(0)], checkpoints=[checkpoint(), checkpoint(sigs=[OK])]),
    "mismatch": chain([link(0)], checkpoints=[checkpoint("MISMATCH")]),
    "checkpoint_revoked": chain([link(0)], checkpoints=[checkpoint(sigs=[OK, "REVOKED"])]),
}


def result(i, outcome, first_diff=None, reason=None, marginal=False, rid=None):
    r = {"record_id": rid or "rec-%d" % i, "outcome": outcome, "marginal": marginal}
    if first_diff:
        r["first_diff"] = first_diff
    if reason:
        r["reason"] = reason
    return r


def replay(results, kernel=True, production=True):
    r = {"rep1_version": "1.0.0", "rep1_digest": "sha256:" + HEX["d"], "rep1_production": production, "results": results}
    if kernel:
        r["kernel"] = {"digest": "sha256:" + HEX["e"], "origin": "bundled"}
    return r


SAME, NEAR = result(0, "IDENTICAL"), result(1, "EQUIVALENT", "value", marginal=True)
DIFF = result(2, "DIVERGENT", "value", "OUTSIDE_TOLERANCE")
NOT = result(3, "NOT_REPLAYABLE", None, "NOT_REPLAYABLE:KERNEL_UNAVAILABLE", rid=EVIL)
REPLAYS = {
    "not_requested": None,
    "not_available": None,
    "identical": replay([SAME]),
    "equivalent": replay([SAME, NEAR]),
    "divergent": replay([SAME, DIFF, NEAR]),
    "not_replayable": replay([NOT, SAME], kernel=False),
    "both": replay([NOT, DIFF]),
    "no_results": replay([]),
    "test_table": replay([SAME, NEAR], production=False),
}


# ------------------------------------------------------------------ the rules

WORST = ["IDENTICAL", "EQUIVALENT", "NOT_REPLAYABLE", "DIVERGENT"]


def compose(fail_fast, pkg, sig, cha, rep):
    """(report, checks that ran)"""
    states = [m["status"] for m in PACKAGES[pkg]["members"]]
    damaged = 70 if "io" in states else 64 if set(states) - {"ok"} else 0
    bits, limits, ran = 0, [], []
    out = {"report_version": "1.0.0", "tool": {"name": "fid-verify", "version": VERSION}, "package": PACKAGES[pkg],
           "signatures": {"status": "skipped"}, "chain": {"status": "skipped"}, "replay": {"status": "skipped"}}

    if not (fail_fast and damaged):
        s = SIGNATURES[sig]
        ran.append("signatures")
        out["signatures"] = {"status": "checked", "report": s}
        bits |= 0 if s["signatures"] and {x["status"] for x in s["signatures"]} == {OK} else 1
        limits.append(TIME if s["signatures"] else UNSIGNED)
    if not (fail_fast and (damaged or bits)):
        c = CHAINS[cha]
        ran.append("chain")
        out["chain"] = {"status": "checked", "report": c}
        good = (c["verdict"] == "VALID" and all(x["status"] == "LINKED" for x in c["links"])
                and all(x["status"] == "MATCH" for x in c["checkpoints"]))
        bits |= 0 if good else 2
        signed = [x["status"] for k in c["checkpoints"] for x in k["signatures"]]
        bits |= 1 if set(signed) - {OK} else 0
        if signed and TIME not in limits:
            limits.append(TIME)
    if not (fail_fast and (damaged or bits)):
        if rep == "not_requested":
            out["replay"] = {"status": "not_requested"}
            limits.append(NOT_REQUESTED)
        elif PACKAGES[pkg]["evidence_tier"] != "points":
            out["replay"] = {"status": "not_applicable"}
            limits.append(NO_POINTS)
        elif rep == "not_available":
            ran.append("replay")
            out["replay"] = {"status": "not_available"}
            limits.append(NO_REPLAY)
            bits |= 8
        else:
            ran.append("replay")
            r = REPLAYS[rep]
            outcomes = [x["outcome"] for x in r["results"]] or ["NOT_REPLAYABLE"]
            worst = max(outcomes, key=WORST.index)
            out["replay"] = dict(r, status=worst)
            bits |= {"DIVERGENT": 4, "NOT_REPLAYABLE": 8}.get(worst, 0)
            if not r["rep1_production"]:
                limits.append(TEST_TABLE)
    out["verdict"] = "ERROR" if damaged else "FAIL" if bits else "PASS"
    out["exit_code"] = damaged or bits
    out["limitations"] = limits
    return out, ran


# ------------------------------------------------------------------ the summary

def safe(s):
    out = []
    for c in s[:120]:
        if c in "\"'\\":
            out.append("\\" + c)
        elif c in "\t\r\n":
            out.append({"\t": "\\t", "\r": "\\r", "\n": "\\n"}[c])
        elif " " <= c <= "~":
            out.append(c)
        else:
            out.append("\\u{%x}" % ord(c))
    return "".join(out) + ("..." if len(s) > 120 else "")


def count(n, one, many):
    return "%d %s" % (n, one if n == 1 else many)


def listed(lines):
    more = ["  ... and %d more" % (len(lines) - 10)] if len(lines) > 10 else []
    return ["  " + x for x in lines[:10]] + more


def summary(r):
    p = r["package"]
    bad = [m for m in p["members"] if m["status"] != "ok"]
    o = ["fid-verify %s, report 1.0.0" % VERSION, "%s (exit code %d)" % (r["verdict"], r["exit_code"]),
         "package     format %s, tier %s, %s, %s" % (p["format_version"], p["evidence_tier"],
                                                     count(len(p["members"]), "file", "files"),
                                                     "%d not intact" % len(bad) if bad else "intact")]
    o += listed(["%s: %s" % (m["status"], safe(m["path"])) for m in bad])
    s = r["signatures"].get("report")
    if s is None:
        o.append("signatures  skipped")
    elif not s["signatures"]:
        o.append("signatures  none")
    else:
        good = [x for x in s["signatures"] if x["status"] == OK]
        rest = [x for x in s["signatures"] if x["status"] != OK]
        o.append("signatures  %d of %d valid and trusted" % (len(good), len(s["signatures"])))
        o += listed(["%s: %s, %s" % (x["status"], 'key "%s"' % safe(x["key_label"]) if "key_label" in x else "unknown key",
                                     safe(x["envelope"])) for x in rest + good])
    c = r["chain"].get("report")
    if c is None:
        o.append("chain       skipped")
    else:
        off = [x for x in c["links"] if x["status"] != "LINKED"]
        o.append("chain       %s, %s verified, %d of %s linked, %s" % (
            c["verdict"], count(c["entries_verified"], "entry", "entries"), len(c["links"]) - len(off),
            count(len(c["links"]), "result", "results"), count(len(c["checkpoints"]), "checkpoint", "checkpoints")))
        o += listed(["%s at entry %d" % (f["kind"], f["index"]) for f in c["findings"]])
        o += listed(["%s: %s" % (x, safe(k["path"])) for k in c["checkpoints"]
                     for x in ([k["status"]] if k["status"] != "MATCH" else [])
                     + [s["status"] for s in k["signatures"] if s["status"] != OK]])
        o += listed(["%s: %s" % (x["status"], safe(x["record_id"])) for x in off])
    y = r["replay"]
    if "results" not in y:
        o.append("replay      " + y["status"].replace("_", " "))
    else:
        o.append("replay      %s, %s, REP-1 %s" % (y["status"], count(len(y["results"]), "result", "results"), y["rep1_version"]))
        o += listed(["%s: %s%s" % (x["outcome"], safe(x["record_id"]), " (%s)" % safe(x["reason"]) if "reason" in x else "")
                     for x in y["results"] if x["outcome"] in ("DIVERGENT", "NOT_REPLAYABLE")])
    if r["limitations"]:
        o += ["limitations"] + ["  - " + x for x in r["limitations"]]
    return "\n".join(o) + "\n"


# ------------------------------------------------------------------ files

def canonical(v):
    # RFC 8785 for what occurs here: ASCII keys, strings and small integers.
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


NAMED = {
    "all-pass": (False, "points", "two", "checkpoints", "equivalent"),
    "unsigned": (False, "results", "none", "valid", "not_requested"),
    "all-fail": (False, "points", "hostile", "unlinked", "both"),
    "fail-fast": (True, "points", "revoked", "valid", "identical"),
    "damaged": (False, "hostile", "trusted", "valid", "not_requested"),
}


def files():
    with open(SCHEMA, encoding="utf-8") as f:
        schema = json.load(f)
    jsonschema.Draft202012Validator.check_schema(schema)
    validator = jsonschema.Draft202012Validator(schema)

    def full(case):
        r, ran = compose(*case)
        errors = [e.message for e in validator.iter_errors(r)]
        assert not errors, (case, errors[:3])
        return r, ran

    rows = list(itertools.product((False, True), ["points"], SIGNATURES, CHAINS, REPLAYS))
    rows += itertools.product((False, True), [p for p in PACKAGES if p != "points"], ("trusted", "invalid"),
                              ("valid", "broken"), ("not_requested", "identical", "divergent"))
    out = ["mode\tpackage\tsignatures\tchain\treplay\tran\tverdict\texit_code\tsha256"]
    for case in rows:
        r, ran = full(case)
        digest = hashlib.sha256(canonical(r) + b"\n" + summary(r).encode("ascii")).hexdigest()
        out.append("\t".join(["fail_fast" if case[0] else "full", *case[1:], ",".join(ran) or "-", r["verdict"],
                              str(r["exit_code"]), digest]))
    result = {"combos.tsv": "\n".join(out) + "\n"}
    sections = {"packages": PACKAGES, "signatures": SIGNATURES, "chains": CHAINS,
                "replays": {k: v for k, v in REPLAYS.items() if v is not None}}
    result["sections.json"] = json.dumps(sections, indent=1, sort_keys=True) + "\n"
    for name, case in NAMED.items():
        r, _ = full(case)
        result[name + ".json"] = canonical(r).decode("utf-8") + "\n"
        result[name + ".txt"] = summary(r)
    return result


def main():
    check = sys.argv[1:] == ["--check"]
    stale = []
    for name, want in files().items():
        path = os.path.join(HERE, name)
        if check:
            with open(path, encoding="utf-8", newline="") as f:
                if f.read() != want:
                    stale.append(name)
        else:
            with open(path, "w", encoding="utf-8", newline="\n") as f:
                f.write(want)
    if stale:
        sys.exit("differs from the reference: " + ", ".join(stale))


if __name__ == "__main__":
    main()
