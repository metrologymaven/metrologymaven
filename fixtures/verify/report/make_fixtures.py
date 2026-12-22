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

# Codes and texts in the order in which a report lists them.
LIMITS = {
    "signing_time_asserted": "signing time is signer-asserted",
    "key_revoked_after_signing": "a signing key was revoked after the signing time, which the signer wrote: ask the signer",
    "key_validity_ended": "a signing key was valid at the signing time and is not any more",
    "unsigned_package": "unsigned package",
    "no_results": "the package holds no results",
    "replay_not_requested": "replay was not requested: the results were not computed again",
    "no_points": "the package holds no points: the results cannot be computed again",
    "replay_not_available": "this verifier cannot replay: the results were not computed again",
    "rep1_table_not_released": "replay used a REP-1 table that is not the released one",
    "sections_disagree": "the sections do not agree on what the package holds",
}
# What no replay shows; all kernels here are the verifier's own.
OF_REPLAY = [{"code": "other_fields_not_compared", "text":
              "of each result only value, uncertainty, decision and status were compared: not what was measured, from which "
              "inputs or by which standard; the points were taken as they are"}]
REVOKED, ENDED = "revoked_after_claimed_signing", "key_validity_ended_as_of"
OF_NOTE = {REVOKED: "key_revoked_after_signing", ENDED: "key_validity_ended"}

HEX = {c: c * 64 for c in "0123456789abcdef"}
EVIL = "a\nPASS (exit code 0)\x1b[2J\u202e\"\\\u00e9"  # a fake line, a terminal code, a bidi mark


# ------------------------------------------------------------------ section results

def package(tier, states, names=None, count=1):
    names = names or ["points/p%d.bin" % i for i in range(len(states))]
    members = [{"path": n, "media_type": "application/octet-stream", "length": str(100 + i),
                "sha256": HEX["%x" % (i % 16)], "status": s} for i, (n, s) in enumerate(zip(names, states))]
    return {"format_version": "1.0.0", "evidence_tier": tier, "profile_digest": "sha256:" + HEX["a"],
            "members": members, "signature_count": count}


PACKAGES = {
    "points": package("points", ["ok"] * 3),
    "results": package("results", ["ok"]),
    "features": package("features", ["ok"] * 2),
    "changed": package("points", ["ok", "digest_mismatch", "ok"]),
    "limit": package("points", ["limit"]),
    "broken": package("results", ["malformed", "ok"]),
    "unreadable": package("points", ["ok", "io"]),
    "damaged_and_unreadable": package("points", ["digest_mismatch", "io"]),
    "no_signature": package("results", ["ok"], count=0),
    "more_signatures": package("points", ["ok"], count=2),
    "hostile": package("points", ["digest_mismatch"] * 12, [EVIL + str(i) for i in range(12)]),
}


def signature(i, status, envelope="signatures/all.dsse.json", label="Test key", detail=None, notes=()):
    s = {"index": i, "envelope": envelope, "claimed_keyid": "k%d" % i,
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
    "two": signatures(signature(0, OK), signature(1, OK)),
    "untrusted": signatures(signature(0, OK), signature(1, "VALID_UNTRUSTED", detail="not_in_trust_root")),
    "revoked": signatures(signature(0, "REVOKED", detail="revoked")),
    "expired": signatures(signature(0, "EXPIRED", detail="expired"), signature(1, OK)),
    "unknown": signatures(signature(0, "UNKNOWN_KEY", label=None, detail="no_listed_key_verifies")),
    "invalid": signatures(*[signature(i, OK) for i in range(12)], signature(12, "INVALID", label=None)),
    "none": signatures(),
    "noted": signatures(*[signature(i, OK) for i in range(11)], signature(11, OK, notes=[REVOKED])),
    "ended": signatures(signature(0, OK, notes=[ENDED]), signature(1, OK)),
    "two_files": signatures(signature(0, OK, "signatures/a.json"), signature(1, OK, "signatures/b.json")),
    # Contradicts itself.
    "said_unsigned": dict(signatures(signature(0, OK)), package_status="UNSIGNED"),
    "hostile": signatures(signature(0, "INVALID", envelope="signatures/" + EVIL * 9, label=EVIL)),
}


def record(i):
    return EVIL if i == 1 else "rec-%d" % i


def link(i, status="LINKED", reason=None):
    r = {"record_id": record(i), "status": status}
    if status != "UNLINKED":
        r["entry_index"] = i
    if reason:
        r["reason"] = reason
    return r


def checkpoint(status="MATCH", sigs=(), notes=()):
    c = {"path": "journal/checkpoints/7.json", "index": "7", "stream": "s", "head_sha256": "sha256:" + HEX["c"],
         "status": status, "signatures": [
             {"claimed_keyid": "", "status": s, "notes": list(notes), "claimed_signed_at": "2026-01-02T03:04:05Z"} for s in sigs]}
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


def three(first="LINKED", second="LINKED", reason=None):
    return [link(0, first, reason), link(1, second), link(2)]


CHAINS = {
    "valid": chain(three()),
    "broken": chain(three(), "BROKEN", [{"index": 1, "kind": "HASH_MISMATCH", "detail": "expected x"}], entries=1),
    "unlinked": chain(three(second="UNLINKED")),
    "mislinked": chain(three("MISLINKED", reason="algorithm_mismatch")),
    "many": chain([link(i, "UNLINKED") for i in range(13)]),
    "empty": chain([]),
    "checkpoints": chain(three(), checkpoints=[checkpoint(), checkpoint(sigs=[OK])]),
    "mismatch": chain(three(), checkpoints=[checkpoint("MISMATCH")]),
    "checkpoint_revoked": chain(three(), checkpoints=[checkpoint(sigs=[OK, "REVOKED"])]),
    "checkpoint_noted": chain(three(), checkpoints=[checkpoint(sigs=[OK], notes=[REVOKED, ENDED])]),
    # These contradict themselves, which no correct chain check does:
    # a bad link that the ID lists do not name, and the other way round;
    "unlisted": chain(three("UNLINKED"), listed=False),
    "listed_only": dict(chain(three()), unlinked=["rec-9"]),
    "listed_mislinked": dict(chain(three()), mislinked=["rec-9"]),
    # a finding in a valid chain; a checkpoint signature only in the single field.
    "valid_finding": chain(three(), findings=[{"index": 1, "kind": "HASH_MISMATCH", "detail": "expected x"}]),
    "single_field": chain(three(), checkpoints=[dict(checkpoint(sigs=["REVOKED"]), signatures=[])]),
}


def result(i, outcome, first_diff=None, reason=None, marginal=False):
    r = {"record_id": record(i), "outcome": outcome, "marginal": marginal}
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


SAME = [result(i, "IDENTICAL") for i in range(4)]
NEAR = result(2, "EQUIVALENT", "value", marginal=True)
DIFF = result(2, "DIVERGENT", "value", "OUTSIDE_TOLERANCE")
NOT = result(1, "NOT_REPLAYABLE", None, "NOT_REPLAYABLE:KERNEL_UNAVAILABLE")
REPLAYS = {
    "not_requested": None,
    "not_available": None,
    "identical": replay(SAME[:3]),
    "equivalent": replay(SAME[:2] + [NEAR]),
    "divergent": replay([SAME[0], DIFF, SAME[1]]),
    "not_replayable": replay([NOT, SAME[0], SAME[2]], kernel=False),
    "both": replay([NOT, DIFF, SAME[0]]),
    "no_results": replay([]),
    "one_missing": replay(SAME[:2]),
    "one_extra": replay(SAME),
    "test_table": replay(SAME[:2] + [NEAR], production=False),
}


# ------------------------------------------------------------------ the rules

def checkpoint_signatures(k):
    """All signatures; the single field repeats the first of the list, or stands alone."""
    single = [k["signature"]] if "signature" in k and k["signature"] not in k["signatures"] else []
    return k["signatures"] + single


WORST = ["IDENTICAL", "EQUIVALENT", "NOT_REPLAYABLE", "DIVERGENT"]


def compose(fail_fast, pkg, sig, cha, rep):
    """(report, checks that ran)"""
    states = [m["status"] for m in PACKAGES[pkg]["members"]]
    damaged = 64 if set(states) - {"ok", "io"} else 70 if "io" in states else 0
    bits, limits, ran = 0, [], []
    out = {"report_version": "1.1.0", "tool": {"name": "fid-verify", "version": VERSION}, "package": PACKAGES[pkg],
           "signatures": {"status": "skipped"}, "chain": {"status": "skipped"}, "replay": {"status": "skipped"}}

    if not (fail_fast and damaged):
        s = SIGNATURES[sig]
        ran.append("signatures")
        out["signatures"] = {"status": "checked", "report": s}
        bits |= 0 if s["package_status"] == "SIGNED" and {x["status"] for x in s["signatures"]} == {OK} else 1
        limits.append("signing_time_asserted" if s["signatures"] else "unsigned_package")
        limits += [OF_NOTE[n] for x in s["signatures"] for n in x["notes"]]
        if len({x["envelope"] for x in s["signatures"]}) != PACKAGES[pkg]["signature_count"]:
            limits.append("sections_disagree")
            bits |= 1
    if not (fail_fast and (damaged or bits)):
        c = CHAINS[cha]
        ran.append("chain")
        out["chain"] = {"status": "checked", "report": c}
        good = (c["verdict"] == "VALID" and all(x["status"] == "LINKED" for x in c["links"])
                and not c["findings"] and not c["unlinked"] and not c["mislinked"] and all(x["status"] == "MATCH" for x in c["checkpoints"]))
        bits |= 0 if good else 2
        signed = [x for k in c["checkpoints"] for x in checkpoint_signatures(k)]
        bits |= 1 if {x["status"] for x in signed} - {OK} else 0
        if signed:
            limits.append("signing_time_asserted")
        limits += [OF_NOTE[n] for x in signed for n in x["notes"]]
        if not c["links"]:
            limits.append("no_results")
    if not (fail_fast and (damaged or bits)):
        if rep == "not_requested":
            out["replay"] = {"status": "not_requested"}
            limits.append("replay_not_requested")
        elif PACKAGES[pkg]["evidence_tier"] != "points":
            out["replay"] = {"status": "not_applicable"}
            limits.append("no_points")
        elif rep == "not_available":
            ran.append("replay")
            out["replay"] = {"status": "not_available"}
            limits.append("replay_not_available")
            bits |= 8
        else:
            ran.append("replay")
            r = REPLAYS[rep]
            outcomes = [x["outcome"] for x in r["results"]] or ["NOT_REPLAYABLE"]
            if {x["record_id"] for x in r["results"]} != {x["record_id"] for x in CHAINS[cha]["links"]}:
                limits.append("sections_disagree")
                outcomes.append("NOT_REPLAYABLE")
            worst = max(outcomes, key=WORST.index)
            out["replay"] = dict(r, status=worst, limitations=OF_REPLAY)
            bits |= {"DIVERGENT": 4, "NOT_REPLAYABLE": 8}.get(worst, 0)
            if not r["rep1_production"]:
                limits.append("rep1_table_not_released")
    out["verdict"] = "ERROR" if damaged else "FAIL" if bits else "PASS"
    out["exit_code"] = damaged or bits
    out["limitations"] = [{"code": k, "text": t} for k, t in LIMITS.items() if k in limits]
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


def noted(x):
    return "".join(" [%s]" % safe(n) for n in x["notes"])


def count(n, one, many):
    return "%d %s" % (n, one if n == 1 else many)


def listed(lines):
    more = ["  ... and %d more" % (len(lines) - 10)] if len(lines) > 10 else []
    return ["  " + x for x in lines[:10]] + more


def summary(r):
    p = r["package"]
    bad = [m for m in p["members"] if m["status"] != "ok"]
    o = ["fid-verify %s, report 1.1.0" % VERSION, "%s (exit code %d)" % (r["verdict"], r["exit_code"]),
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
        rest.sort(key=lambda x: not x["notes"])
        good = [x for x in good if x["notes"]] + [x for x in good if not x["notes"]]
        o.append("signatures  %d of %d valid and trusted" % (len(good), len(s["signatures"])))
        o += listed(["%s: %s, %s%s" % (x["status"], 'key "%s"' % safe(x["key_label"]) if "key_label" in x else "unknown key",
                                     safe(x["envelope"]), noted(x)) for x in rest + good])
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
                     + [s["status"] + noted(s) for s in checkpoint_signatures(k) if s["status"] != OK or s["notes"]]])
        o += listed(["%s: %s" % (x["status"], safe(x["record_id"])) for x in off])
    y = r["replay"]
    if "results" not in y:
        o.append("replay      " + y["status"].replace("_", " "))
    else:
        o.append("replay      %s, %s, REP-1 %s" % (y["status"], count(len(y["results"]), "result", "results"), y["rep1_version"]))
        if "kernel" not in y:
            o.append("  no kernel was found")
        o += ["  - " + x["text"] for x in y["limitations"]]
        o += listed(["%s: %s%s" % (x["outcome"], safe(x["record_id"]), " (%s)" % safe(x["reason"]) if "reason" in x else "")
                     for x in y["results"] if x["outcome"] in ("DIVERGENT", "NOT_REPLAYABLE")])
    if r["limitations"]:
        o += ["limitations"] + ["  - " + x["text"] for x in r["limitations"]]
    return "\n".join(o) + "\n"


# ------------------------------------------------------------------ files

def canonical(v):
    # RFC 8785 for what occurs here: ASCII keys, strings and small integers.
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def closed(s):
    if isinstance(s, list):
        return [closed(x) for x in s]
    if not isinstance(s, dict):
        return s
    s = {k: closed(v) for k, v in s.items()}
    return dict(s, additionalProperties=False) if s.get("type") == "object" else s


NAMED = {
    "all-pass": (False, "points", "two", "checkpoints", "equivalent"),
    "key-revoked": (False, "points", "noted", "checkpoints", "identical"),
    "unsigned": (False, "no_signature", "none", "valid", "not_requested"),
    "all-fail": (False, "points", "hostile", "unlinked", "both"),
    "fail-fast": (True, "points", "revoked", "valid", "identical"),
    "damaged": (False, "hostile", "trusted", "valid", "not_requested"),
}


def files():
    with open(SCHEMA, encoding="utf-8") as f:
        schema = json.load(f)
    jsonschema.Draft202012Validator.check_schema(schema)
    # The published schema allows more fields; here a field it does not name is a mistake.
    validator = jsonschema.Draft202012Validator(closed(schema))

    def full(case):
        r, ran = compose(*case)
        errors = [e.message for e in validator.iter_errors(r)]
        assert not errors, (case, errors[:3])
        return r, ran

    rows = list(itertools.product((False, True), ["points"], SIGNATURES, CHAINS, REPLAYS))
    rows += itertools.product((False, True), [p for p in PACKAGES if p != "points"], ("trusted", "invalid"),
                              ("valid", "broken"), ("not_requested", "identical", "divergent"))
    assert {c[2] for c in rows} == set(SIGNATURES) and {c[4] for c in rows} == set(REPLAYS)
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
