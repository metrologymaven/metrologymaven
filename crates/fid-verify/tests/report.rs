//! TRUST.VERIFY.REPORT: composition, verdict, exit code, JSON and summary.
//!
//! The expected reports and summaries come from `fixtures/verify/report/make_fixtures.py`, which
//! applies the rules on its own and validates every report against the published schema.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_chain::ckpt::{CheckpointResult, CheckpointSigResult, CheckpointStatus};
use fid_chain::links::{ChainReport, ChainVerdict, Finding, FindingKind};
use fid_chain::reslink::{LinkResult, LinkStatus, MislinkReason};
use fid_pkg::reader::{InventoryTier, MemberReport, MemberState, PackageInventory};
use fid_rep::{NotReplayableCause, Outcome};
use fid_sign_core::troot::{PackageStatus, SignatureEntry, SignatureReport, SignatureStatus};
use fid_testkit::sha256_hex;
use fid_types::Digest;
use fid_verify::report::{
    compose, schema, Checks, Limitation, Mode, Options, Replay, ReplayRun, ReplayStatus, SectionStatus, Verdict,
    VerificationReport, EXIT_SIGNATURES, REPORT_VERSION,
};
use fid_vreplay::compare::{FieldPath, PackageOutcome, Reason, ResultOutcome};
use fid_vreplay::kart::Origin;
use std::collections::BTreeSet;

const VERSION: &str = "0.0.0-test";

fn read(name: &str) -> String {
    std::fs::read_to_string(format!("{}/fixtures/verify/report/{name}", fid_testkit::WORKSPACE_ROOT)).unwrap()
}

// ------------------------------------------------------------------ section results from JSON

fn at<'a>(v: &'a CValue, key: &str) -> Option<&'a CValue> {
    let CValue::Obj(o) = v else { panic!("no object") };
    o.get(key)
}

fn arr<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    let Some(CValue::Arr(a)) = at(v, key) else { panic!("{key}: no list") };
    a
}

fn opt(v: &CValue, key: &str) -> Option<String> {
    at(v, key).map(|s| if let CValue::Str(s) = s { s.clone() } else { panic!("{key}: no string") })
}

fn string(v: &CValue, key: &str) -> String {
    opt(v, key).unwrap_or_else(|| panic!("{key} missing"))
}

fn num(v: &CValue, key: &str) -> u32 {
    let Some(CValue::Num(n)) = at(v, key) else { panic!("{key}: no number") };
    format!("{n}").parse().unwrap()
}

fn strings(v: &CValue, key: &str) -> Vec<String> {
    arr(v, key).iter().map(|s| if let CValue::Str(s) = s { s.clone() } else { panic!("{key}") }).collect()
}

fn digest(s: &str) -> Digest {
    Digest::parse(s).unwrap()
}

fn package(v: &CValue) -> PackageInventory {
    let state = |s: &str| {
        [MemberState::Ok, MemberState::DigestMismatch, MemberState::Limit, MemberState::Malformed, MemberState::Io]
            .into_iter()
            .find(|m| m.as_str() == s)
            .unwrap()
    };
    PackageInventory {
        format_version: string(v, "format_version"),
        evidence_tier: [InventoryTier::Results, InventoryTier::Features, InventoryTier::Points]
            .into_iter()
            .find(|t| t.as_str() == string(v, "evidence_tier"))
            .unwrap(),
        profile_digest: string(v, "profile_digest"),
        members: arr(v, "members")
            .iter()
            .map(|m| MemberReport {
                path: string(m, "path"),
                media_type: string(m, "media_type"),
                length: string(m, "length"),
                sha256: string(m, "sha256"),
                status: state(&string(m, "status")),
            })
            .collect(),
        signature_count: num(v, "signature_count"),
    }
}

fn sig_status(s: &str) -> SignatureStatus {
    use SignatureStatus::{Expired, Invalid, Revoked, UnknownKey, ValidTrusted, ValidUntrusted};
    [ValidTrusted, ValidUntrusted, Revoked, Expired, Invalid, UnknownKey].into_iter().find(|x| x.as_str() == s).unwrap()
}

fn signatures(v: &CValue) -> SignatureReport {
    SignatureReport {
        package_status: if string(v, "package_status") == "SIGNED" {
            PackageStatus::Signed
        } else {
            PackageStatus::Unsigned
        },
        statement_sha256: opt(v, "statement_sha256"),
        signatures: arr(v, "signatures")
            .iter()
            .map(|s| SignatureEntry {
                index: num(s, "index"),
                envelope: string(s, "envelope"),
                claimed_keyid: string(s, "claimed_keyid"),
                fingerprint: opt(s, "fingerprint"),
                key_label: opt(s, "key_label"),
                status: sig_status(&string(s, "status")),
                detail: opt(s, "detail"),
                notes: strings(s, "notes"),
                claimed_signed_at: opt(s, "claimed_signed_at"),
                claimed_meaning_code: opt(s, "claimed_meaning_code"),
            })
            .collect(),
    }
}

fn chain(v: &CValue) -> ChainReport {
    let sig = |s: &CValue| CheckpointSigResult {
        claimed_keyid: string(s, "claimed_keyid"),
        fingerprint: opt(s, "fingerprint"),
        key_label: opt(s, "key_label"),
        status: sig_status(&string(s, "status")),
        detail: opt(s, "detail"),
        notes: strings(s, "notes"),
        claimed_signed_at: string(s, "claimed_signed_at"),
    };
    ChainReport {
        verdict: if string(v, "verdict") == "VALID" { ChainVerdict::Valid } else { ChainVerdict::Broken },
        entries_verified: num(v, "entries_verified").into(),
        findings: arr(v, "findings")
            .iter()
            .map(|f| {
                assert_eq!(string(f, "kind"), "HASH_MISMATCH");
                Finding { index: num(f, "index").into(), kind: FindingKind::HashMismatch, detail: string(f, "detail") }
            })
            .collect(),
        checkpoints: arr(v, "checkpoints")
            .iter()
            .map(|c| CheckpointResult {
                path: string(c, "path"),
                index: opt(c, "index").map(|i| i.parse().unwrap()),
                stream: opt(c, "stream"),
                head_sha256: opt(c, "head_sha256").map(|d| digest(&d)),
                status: match string(c, "status").as_str() {
                    "MATCH" => CheckpointStatus::Match,
                    "MISMATCH" => CheckpointStatus::Mismatch,
                    other => panic!("{other}"),
                },
                error_code: None,
                detail: opt(c, "detail"),
                signature: at(c, "signature").map(sig),
                signatures: arr(c, "signatures").iter().map(sig).collect(),
            })
            .collect(),
        links: arr(v, "links")
            .iter()
            .map(|l| LinkResult {
                record_id: string(l, "record_id"),
                status: match string(l, "status").as_str() {
                    "LINKED" => LinkStatus::Linked,
                    "UNLINKED" => LinkStatus::Unlinked,
                    "MISLINKED" => LinkStatus::Mislinked,
                    other => panic!("{other}"),
                },
                entry_index: at(l, "entry_index").map(|_| num(l, "entry_index").into()),
                reason: opt(l, "reason").map(|r| {
                    assert_eq!(r, "algorithm_mismatch");
                    MislinkReason::AlgorithmMismatch
                }),
            })
            .collect(),
        unlinked: strings(v, "unlinked"),
        mislinked: strings(v, "mislinked"),
    }
}

fn replay(v: &CValue) -> ReplayRun {
    let results = arr(v, "results").iter().map(|r| ResultOutcome {
        record_id: string(r, "record_id"),
        outcome: match string(r, "outcome").as_str() {
            "IDENTICAL" => Outcome::Identical,
            "EQUIVALENT" => Outcome::Equivalent,
            "DIVERGENT" => Outcome::Divergent,
            "NOT_REPLAYABLE" => Outcome::NotReplayable(NotReplayableCause::Other),
            other => panic!("{other}"),
        },
        first_diff: opt(r, "first_diff").map(|f| {
            assert_eq!(f, "value");
            FieldPath::Value
        }),
        reason: opt(r, "reason").map(|r| match r.as_str() {
            "OUTSIDE_TOLERANCE" => Reason::OutsideTolerance,
            other => Reason::NotReplayable(other.strip_prefix("NOT_REPLAYABLE:").unwrap().to_string()),
        }),
        marginal: at(r, "marginal") == Some(&CValue::Bool(true)),
    });
    ReplayRun {
        package: PackageOutcome {
            // Deliberately always good: the report must count the results themselves.
            outcome: Outcome::Identical,
            results: results.collect(),
            rep1_version: string(v, "rep1_version"),
            rep1_digest: digest(&string(v, "rep1_digest")),
            rep1_production: at(v, "rep1_production") == Some(&CValue::Bool(true)),
        },
        kernel: at(v, "kernel").map(|k| {
            assert_eq!(string(k, "origin"), "bundled");
            (digest(&string(k, "digest")), Origin::Bundled)
        }),
    }
}

/// Checks that give prepared results, and note which of them ran.
struct Prepared<'a> {
    sections: &'a CValue,
    signatures: &'a str,
    chain: &'a str,
    replay: &'a str,
    ran: Vec<&'static str>,
}

impl Prepared<'_> {
    fn part(&self, kind: &str, name: &str) -> &CValue {
        at(at(self.sections, kind).unwrap(), name).unwrap_or_else(|| panic!("{kind}/{name}"))
    }
}

impl Checks for Prepared<'_> {
    type Error = String;
    fn signatures(&mut self) -> Result<SignatureReport, String> {
        self.ran.push("signatures");
        Ok(signatures(self.part("signatures", self.signatures)))
    }
    fn chain(&mut self) -> Result<ChainReport, String> {
        self.ran.push("chain");
        Ok(chain(self.part("chains", self.chain)))
    }
    fn replay(&mut self) -> Result<Replay, String> {
        self.ran.push("replay");
        Ok(match self.replay {
            "not_available" => Replay::NotAvailable,
            name => Replay::Done(replay(self.part("replays", name))),
        })
    }
}

fn run(sections: &CValue, mode: &str, parts: [&str; 4]) -> (VerificationReport, String) {
    let mode = match mode {
        "full" => Mode::Full,
        "fail_fast" => Mode::FailFast,
        other => panic!("{other}"),
    };
    let [pkg, signatures, chain, replay] = parts;
    let mut checks = Prepared { sections, signatures, chain, replay, ran: Vec::new() };
    let inventory = package(checks.part("packages", pkg));
    let options = Options { mode, replay: replay != "not_requested" };
    let mut report = compose(inventory, options, &mut checks).unwrap();
    assert_eq!((report.tool.name.as_str(), report.tool.version.as_str()), ("fid-verify", env!("CARGO_PKG_VERSION")));
    report.tool.version = VERSION.to_string();
    let ran = if checks.ran.is_empty() { "-".to_string() } else { checks.ran.join(",") };
    (report, ran)
}

fn sections() -> CValue {
    parse(read("sections.json").as_bytes()).unwrap()
}

// ------------------------------------------------------------------ tests

/// AC-1 to AC-4, and REQ-001 to 003, 005, 006: every combination gives the verdict, the exit
/// code, the checks that ran, the report and the summary of the independent reference.
#[test]
fn every_combination() {
    let sections = sections();
    let table = read("combos.tsv");
    let mut lines = table.lines();
    assert_eq!(lines.next().unwrap(), "mode\tpackage\tsignatures\tchain\treplay\tran\tverdict\texit_code\tsha256");
    let mut exits = BTreeSet::new();
    let mut n = 0;
    for line in lines {
        let f: Vec<&str> = line.split('\t').collect();
        let [mode, pkg, sig, cha, rep, ran, verdict, exit, sha] = f[..] else { panic!("{line}") };
        let (r, did) = run(&sections, mode, [pkg, sig, cha, rep]);
        assert_eq!(did, ran, "{line}");
        assert_eq!((r.verdict.as_str(), r.exit_code.to_string().as_str()), (verdict, exit), "{line}");
        let mut bytes = r.to_canonical_bytes().unwrap();
        bytes.push(b'\n');
        bytes.extend_from_slice(r.summary().as_bytes());
        assert_eq!(
            sha256_hex(&bytes).strip_prefix("sha256:"),
            Some(sha),
            "{line}\n{}",
            String::from_utf8_lossy(&bytes)
        );
        exits.insert(r.exit_code);
        n += 1;
    }
    assert_eq!(n, 4_530);
    // 12 is not possible: one status per replay, and DIVERGENT outweighs NOT_REPLAYABLE.
    assert_eq!(exits, BTreeSet::from([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 64, 70]));
}

/// AC-1, AC-3, AC-5: the files to read, byte for byte.
#[test]
fn named_reports() {
    let sections = sections();
    for (name, mode, parts) in [
        ("all-pass", "full", ["points", "two", "checkpoints", "equivalent"]),
        ("key-revoked", "full", ["points", "noted", "checkpoints", "identical"]),
        ("unsigned", "full", ["no_signature", "none", "valid", "not_requested"]),
        ("all-fail", "full", ["points", "hostile", "unlinked", "both"]),
        ("fail-fast", "fail_fast", ["points", "revoked", "valid", "identical"]),
        ("damaged", "full", ["hostile", "trusted", "valid", "not_requested"]),
    ] {
        let (r, _) = run(&sections, mode, parts);
        let json = String::from_utf8(r.to_canonical_bytes().unwrap()).unwrap();
        assert_eq!(json + "\n", read(&format!("{name}.json")), "{name}");
        assert_eq!(r.summary(), read(&format!("{name}.txt")), "{name}");
    }
    let (r, _) = run(&sections, "full", ["no_signature", "none", "valid", "not_requested"]);
    assert_eq!((r.verdict, r.exit_code), (Verdict::Fail, EXIT_SIGNATURES));
    assert!(r.limitations.iter().any(|l| l.code == Limitation::UnsignedPackage && l.text == "unsigned package"));
    let (r, _) = run(&sections, "fail_fast", ["points", "revoked", "valid", "identical"]);
    assert_eq!((r.chain.status, r.replay.status), (SectionStatus::Skipped, ReplayStatus::Skipped));
}

/// A key revoked after the signing time, which a thief of the key can choose, is named in a
/// passing report, before the signatures without a note.
#[test]
fn revoked_key_is_not_hidden() {
    let (r, _) = run(&sections(), "full", ["points", "noted", "checkpoints", "identical"]);
    assert_eq!(r.verdict, Verdict::Pass);
    assert!(r.limitations.iter().any(|l| l.code == Limitation::KeyRevokedAfterSigning));
    let s = r.summary();
    let first = s.lines().find(|l| l.starts_with("  VALID_TRUSTED")).unwrap();
    assert!(first.ends_with("[revoked_after_claimed_signing]"), "{s}");
    assert!(s.contains("a signing key was revoked after the signing time"));
    // The note strings are the ones the signature check writes.
    let known = fid_sign_core::troot::NOTES;
    assert_eq!(known, ["key_validity_ended_as_of", "revoked_after_claimed_signing"]);
}

/// Text from a package cannot add a line, a terminal code or a bidi mark to the summary.
#[test]
fn summary_is_plain_text() {
    let sections = sections();
    for parts in [["hostile", "hostile", "unlinked", "both"], ["points", "hostile", "unlinked", "both"]] {
        let (r, _) = run(&sections, "full", parts);
        let s = r.summary();
        assert!(s.bytes().all(|b| b == b'\n' || (b' '..=b'~').contains(&b)), "{s}");
        assert_eq!(s.lines().filter(|l| l.starts_with("PASS")).count(), 0);
        assert!(s.lines().count() < 60 && s.lines().all(|l| l.len() < 1_800));
    }
}

/// REQ-004: the published schema is the schema of the Rust types. `FID_UPDATE_SCHEMAS=1`
/// rewrites it after a deliberate change.
#[test]
fn published_schema() {
    let path = format!("{}/schema/verify-report-1.json", fid_testkit::WORKSPACE_ROOT);
    let mut want = String::from_utf8(to_canonical_bytes(&schema()).unwrap()).unwrap();
    want.push('\n');
    if std::env::var_os("FID_UPDATE_SCHEMAS").is_some() {
        std::fs::write(&path, &want).unwrap();
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), want, "regenerate with FID_UPDATE_SCHEMAS=1");
    // A published version never changes: raise REPORT_VERSION first (the minor for a new optional
    // or required field, the major for anything else), then write the new digest here.
    let pinned = [
        ("1.0.0", "sha256:df7e34cc24fece21abd2a33650852440ad994f2b78494a865205e386c11ccf39"),
        ("1.1.0", "sha256:d3664525d4377e702f254a4695bf022639bbad903a749ddb08bf2a5a57428753"),
        ("1.2.0", "sha256:461d9134fb32f7b0872b9696db9760cda7f40d64dbf3e5c8cd410edfab78cd2b"),
    ];
    let last = pinned[pinned.len() - 1];
    assert_eq!((REPORT_VERSION, sha256_hex(want.as_bytes()).as_str()), last);
}

/// A check that cannot run ends the run without a report, and later checks are not called.
#[test]
fn check_errors_are_passed_on() {
    struct Broken(u8);
    impl Checks for Broken {
        type Error = &'static str;
        fn signatures(&mut self) -> Result<SignatureReport, &'static str> {
            self.0 += 1;
            Err("troot.malformed")
        }
        fn chain(&mut self) -> Result<ChainReport, &'static str> {
            panic!("called after an error")
        }
        fn replay(&mut self) -> Result<Replay, &'static str> {
            panic!("called after an error")
        }
    }
    let inventory = package(at(at(&sections(), "packages").unwrap(), "points").unwrap());
    let mut checks = Broken(0);
    assert_eq!(compose(inventory, Options::default(), &mut checks).unwrap_err(), "troot.malformed");
    assert_eq!(checks.0, 1);
}
