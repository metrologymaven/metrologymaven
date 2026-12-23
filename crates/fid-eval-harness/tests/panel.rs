//! AGENT.HARNESS.PANEL. All runs, reviewers and verdicts are synthetic.
//! Invoke the binary on private copies. Never append to the checked-in archive.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_eval_harness::record::{ArchivedRunRecord, Fraction, UntrustedText};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const MODEL: &str = "fixture-model-91";
const ADAPTER: &str = "fixture-adapter-37";
const RUNS: [&str; 3] = ["a", "b", "c"];

struct Work(PathBuf);

impl Work {
    fn new() -> Self {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let dir = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("fid-panel-{:032x}", u128::from_le_bytes(nonce)));
        fs::create_dir(&dir).unwrap();
        let work = Self(dir);
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/agent/harness/panel");
        for run in RUNS {
            let target = work.runs().join(run);
            fs::create_dir_all(&target).unwrap();
            for name in ["run-record.json", "panel.jsonl"] {
                fs::copy(fixture.join(run).join(name), target.join(name)).unwrap();
            }
        }
        work
    }

    fn runs(&self) -> PathBuf {
        self.0.join("runs")
    }

    fn panel(&self, command: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_fid-eval-harness"))
            .args(["panel", command, "--runs"])
            .arg(self.runs())
            .args(args)
            .output()
            .unwrap()
    }

    fn report(&self) -> CValue {
        let bytes = success(self.panel("report", &[]));
        parse(&bytes).unwrap()
    }

    fn edit(&self, run: &str, change: impl FnOnce(&mut ArchivedRunRecord)) {
        let path = self.runs().join(run).join("run-record.json");
        let mut record = ArchivedRunRecord::from_json(&fs::read(&path).unwrap(), run).unwrap();
        change(&mut record);
        fs::write(path, record.to_canonical_json().unwrap()).unwrap();
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn success(out: Output) -> Vec<u8> {
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

fn refused(out: Output, code: &str) {
    assert!(!out.status.success());
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(error.contains(code), "expected {code}, got {error}");
}

fn object(value: &CValue) -> &BTreeMap<String, CValue> {
    let CValue::Obj(m) = value else { panic!("expected object: {value:?}") };
    m
}

fn array<'a>(value: &'a CValue, key: &str) -> &'a [CValue] {
    let CValue::Arr(items) = &object(value)[key] else { panic!("expected array: {key}") };
    items
}

fn string(value: &CValue) -> &str {
    let CValue::Str(s) = value else { panic!("expected string: {value:?}") };
    s
}

// Parsed JSON numbers and Rust unsigned integers have different CValue
// variants. Compare their exact wire representations.
fn exact(actual: &CValue, expected: CValue) {
    assert_eq!(to_canonical_bytes(actual).unwrap(), to_canonical_bytes(&expected).unwrap());
}

fn fraction(actual: &CValue, num: u64, den: u64) {
    exact(actual, Fraction { num, den }.to_cvalue());
}

fn only<'a>(doc: &'a CValue, section: &str) -> &'a BTreeMap<String, CValue> {
    let [group] = array(doc, section) else { panic!("expected one group for {section}: {doc:?}") };
    object(group)
}

/// PANEL-005: the rates come with what is wrong with them.
#[test]
fn a_report_on_runs_that_nobody_can_check_says_so() {
    let work = Work::new();
    let digest = fid_types::Digest::TOMBSTONE;
    for run in RUNS {
        work.edit(run, |r| {
            r.artifact_digests.retain(|name, _| name != "branch-diff.json" && name != "show-brief.json")
        });
    }
    let doc = work.report();
    exact(&object(&doc)["not_recomputable"], CValue::U64(0));
    assert!(!object(&doc).contains_key("statement"));
    work.edit(RUNS[0], |r| {
        r.artifact_digests.insert("branch-diff.json".into(), digest);
    });
    let doc = work.report();
    exact(&object(&doc)["not_recomputable"], CValue::U64(1));
    assert!(string(&object(&doc)["statement"]).contains("must not be published"));

    // `report` on the same runs, as JSON and as text.
    let suite = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_fid-eval-harness"));
        let out = command.arg("report").arg(work.runs()).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        [out.stdout, out.stderr].map(|b| String::from_utf8_lossy(&b).contains("must not be published"))
    };
    let file = work.0.join("suite.json");
    assert_eq!(suite(&[]), [false, true]);
    assert_eq!(suite(&["--out", file.to_str().unwrap()]), [true, false]);
}

#[test]
fn ac1_rates_have_independent_numerators_and_exact_median() {
    let work = Work::new();
    let bytes = success(work.panel("report", &[]));
    assert_eq!(bytes, success(work.panel("report", &[])));
    let doc = parse(&bytes).unwrap();
    let human = only(&doc, "human_adoption");
    let computed = only(&doc, "computed_adoptability");
    for group in [human, computed] {
        assert_eq!(string(&group["task_id"]), "t1");
        assert_eq!(group["declared_model"], UntrustedText::new(MODEL).to_cvalue());
    }
    exact(&human["reviewed_runs"], CValue::U64(3));
    exact(&human["verdicts"], CValue::U64(6));
    exact(&human["adopts"], CValue::U64(4));
    fraction(&human["adoption_rate"], 2, 3);
    // Sorted seconds are 10, 15, 22, 27, 40, 60.
    fraction(&human["median_seconds"], 49, 2);
    exact(&computed["runs"], CValue::U64(3));
    exact(&computed["adoptable"], CValue::U64(2));
    fraction(&computed["adoptable_rate"], 2, 3);
    assert!(!human.contains_key("adoptable_rate"));
    assert!(!computed.contains_key("adoption_rate"));

    // Vary just the computed flag. Equal rates in the fixture must not
    // conceal an accidental dependency between the two sections.
    work.edit("a", |run| run.adoptable = false);
    let updated = work.report();
    assert_eq!(object(&doc)["human_adoption"], object(&updated)["human_adoption"]);
    fraction(&only(&updated, "computed_adoptability")["adoptable_rate"], 1, 3);
}

#[test]
fn concurrent_submissions_at_the_cli_append_exactly_once() {
    let work = Work::new();
    let start = std::sync::Barrier::new(2);
    let submit = || {
        start.wait();
        work.panel(
            "record",
            &["--run", "a", "--reviewer", "r3", "--verdict", "adopt", "--reason", "other", "--seconds", "1"],
        )
    };
    let results = std::thread::scope(|scope| {
        let worker = scope.spawn(submit);
        [submit(), worker.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|r| r.status.success()).count(), 1, "{results:?}");
    let refused = results.iter().find(|r| !r.status.success()).unwrap();
    let message = String::from_utf8_lossy(&refused.stderr);
    assert!(message.contains("duplicate_verdict") || message.contains("panel_busy"), "{message}");
    exact(&only(&work.report(), "human_adoption")["verdicts"], CValue::U64(7));
}

#[test]
fn ac2_duplicate_or_unknown_reviewer_target_makes_no_change() {
    let work = Work::new();
    let path = work.runs().join("a/panel.jsonl");
    let before = fs::read(&path).unwrap();
    let vote = |id: &str| {
        work.panel(
            "record",
            &["--run", id, "--reviewer", "r1", "--verdict", "reject", "--reason", "unsafe", "--seconds", "9"],
        )
    };
    refused(vote("a"), "duplicate_verdict");
    refused(vote("missing"), "unknown_run");
    assert_eq!(fs::read(path).unwrap(), before);
    assert!(!work.runs().join("missing").exists());
    exact(&only(&work.report(), "human_adoption")["verdicts"], CValue::U64(6));
}

#[test]
fn recording_appends_one_verdict_and_keeps_multiline_notes_untrusted() {
    let work = Work::new();
    let path = work.runs().join("a/panel.jsonl");
    let before = fs::read(&path).unwrap();
    let note = "Review \"B17\".\n{\"verdict\":\"reject\"}";
    let args = [
        "--run",
        "a",
        "--reviewer",
        "r3",
        "--verdict",
        "adopt",
        "--reason",
        "other",
        "--seconds",
        "31",
        "--note",
        note,
    ];
    success(work.panel("record", &args));
    let after = fs::read(&path).unwrap();
    let added = after.strip_prefix(&before[..]).expect("prior verdicts must be unchanged");
    assert_eq!(added.iter().filter(|&&c| c == b'\n').count(), 1);
    assert_eq!(added.last(), Some(&b'\n'));
    let vote = parse(added).unwrap();
    let fields = object(&vote);
    assert_eq!(string(&fields["run_id"]), "a");
    assert_eq!(string(&fields["reviewer"]), "r3");
    assert_eq!(string(&fields["verdict"]), "adopt");
    assert_eq!(string(&fields["reason"]), "other");
    assert_eq!(fields["note"], UntrustedText::new(note).to_cvalue());
    exact(&fields["seconds"], CValue::U64(31));
    let date = string(&fields["date"]);
    assert_eq!(date.len(), 10);
    assert!(date.bytes().enumerate().all(|(i, c)| if matches!(i, 4 | 7) { c == b'-' } else { c.is_ascii_digit() }));
    let doc = work.report();
    let human = only(&doc, "human_adoption");
    exact(&human["reviewed_runs"], CValue::U64(3));
    fraction(&human["adoption_rate"], 5, 7);
    fraction(&human["median_seconds"], 27, 1);
    fraction(&only(&doc, "computed_adoptability")["adoptable_rate"], 2, 3);
    refused(work.panel("record", &args), "duplicate_verdict");
    assert_eq!(fs::read(path).unwrap(), after);
}

#[test]
fn unreviewed_runs_stay_in_computed_counts_and_groups_use_task_and_model() {
    let work = Work::new();
    fs::remove_file(work.runs().join("c/panel.jsonl")).unwrap();
    work.edit("b", |r| r.adapter_name = "second-adapter".to_owned());
    let first = work.report();
    let human = only(&first, "human_adoption");
    exact(&human["reviewed_runs"], CValue::U64(2));
    fraction(&human["adoption_rate"], 3, 4);
    fraction(&human["median_seconds"], 31, 1);
    exact(&only(&first, "computed_adoptability")["runs"], CValue::U64(3));

    work.edit("b", |r| r.declared_model = UntrustedText::new("another-model"));
    work.edit("c", |r| r.task_id = "t2".into());
    let split = work.report();
    let groups = |key| {
        array(&split, key)
            .iter()
            .map(|group| {
                let m = object(group);
                (string(&m["task_id"]), string(&object(&m["declared_model"])["text"]))
            })
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(groups("human_adoption"), BTreeSet::from([("t1", MODEL), ("t1", "another-model")]));
    assert_eq!(
        groups("computed_adoptability"),
        BTreeSet::from([("t1", MODEL), ("t1", "another-model"), ("t2", MODEL)])
    );
}

#[test]
fn panel_report_refuses_different_suite_or_harness_versions() {
    let work = Work::new();
    work.edit("a", |r| r.suite_version = "other".into());
    refused(work.panel("report", &[]), "mixed_suite_versions");
    work.edit("a", |r| {
        r.suite_version = "suite-mini@1".into();
        r.harness_version = "other".into();
    });
    refused(work.panel("report", &[]), "mixed_harness_versions");
}

#[test]
fn invalid_vote_fields_do_not_create_a_panel_file() {
    let work = Work::new();
    let path = work.runs().join("a/panel.jsonl");
    fs::remove_file(&path).unwrap();
    for (reviewer, verdict, reason, seconds) in [
        ("", "reject", "other", "8"),
        ("r4", "abstain", "other", "8"),
        ("r4", "reject", "unknown", "8"),
        ("r4", "reject", "unsafe", "-1"),
        ("r4", "reject", "unsafe", "4294967296"),
    ] {
        let output = work.panel(
            "record",
            &["--run", "a", "--reviewer", reviewer, "--verdict", verdict, "--reason", reason, "--seconds", seconds],
        );
        assert!(!output.status.success());
        assert!(!path.exists(), "invalid input created a verdict file");
    }
    success(work.panel(
        "record",
        &["--run", "a", "--reviewer", "r1", "--verdict", "reject", "--reason", "unsafe", "--seconds", "4294967295"],
    ));
    let vote = parse(&fs::read(path).unwrap()).unwrap();
    assert_eq!(object(&vote)["note"], CValue::Null);
    exact(&object(&vote)["seconds"], CValue::U64(u64::from(u32::MAX)));
}

#[test]
fn invalid_archived_votes_are_never_counted_or_appended_to() {
    let work = Work::new();
    let path = work.runs().join("a/panel.jsonl");
    let original = fs::read_to_string(&path).unwrap();
    let append = ["--run", "a", "--reviewer", "r3", "--verdict", "adopt", "--reason", "other", "--seconds", "0"];
    for (bad, code) in [
        (original.replacen(r#""untrusted":true"#, r#""untrusted":false"#, 1), "bad_verdict"),
        (original.replacen(r#""run_id":"a""#, r#""run_id":"b""#, 1), "bad_verdict"),
        (original.replacen("2026-12-14", "2026-02-29", 1), "bad_verdict"),
        (original.replace(r#""reviewer":"r2""#, r#""reviewer":"r1""#), "duplicate_verdict"),
    ] {
        fs::write(&path, &bad).unwrap();
        refused(work.panel("report", &[]), code);
        refused(work.panel("record", &append), code);
        assert_eq!(fs::read_to_string(&path).unwrap(), bad);
    }
}

#[test]
fn recording_uses_the_archived_run_id_and_preserves_an_unterminated_last_line() {
    let work = Work::new();
    let target = work.runs().join("archive-42/artifacts");
    fs::create_dir(target.parent().unwrap()).unwrap();
    fs::rename(work.runs().join("a"), &target).unwrap();
    let path = target.join("panel.jsonl");
    let prior = fs::read_to_string(&path).unwrap().lines().collect::<Vec<_>>().join("\r\n");
    fs::write(&path, &prior).unwrap();
    success(work.panel(
        "record",
        &["--run", "a", "--reviewer", "r3", "--verdict", "reject", "--reason", "other", "--seconds", "0"],
    ));
    let appended = fs::read_to_string(&path).unwrap();
    let new_line = appended.strip_prefix(&prior).unwrap().strip_prefix('\n').unwrap();
    let vote = parse(new_line.as_bytes()).unwrap();
    assert_eq!(string(&object(&vote)["reviewer"]), "r3");
    exact(&only(&work.report(), "human_adoption")["verdicts"], CValue::U64(7));
}

fn check_package(work: &Work, name: &str) -> BTreeSet<String> {
    let out = work.0.join(name);
    let options = ["--out", out.to_str().unwrap()];
    success(work.panel("package", &options));
    let review = out.join("review");
    let index = review.join("index.json");
    // The entire handoff is this one file. Even a stray nested directory,
    // sidecar, symlink or copy of a verdict file fails the allow-list.
    let entries = fs::read_dir(&review).unwrap().map(|e| e.unwrap().path()).collect::<Vec<_>>();
    assert_eq!(entries.as_slice(), std::slice::from_ref(&index));
    assert!(fs::symlink_metadata(&index).unwrap().is_file());
    let wire = fs::read_to_string(&index).unwrap();
    for secret in [MODEL, ADAPTER, "declared_model", "adapter_name", "reviewer", "run_id", "rationale"] {
        assert!(!wire.contains(secret), "blinded package contained {secret}");
    }
    let doc = parse(wire.as_bytes()).unwrap();
    assert_eq!(object(&doc).len(), 2);
    assert_eq!(string(&object(&doc)["format"]), "panel-review/v1");
    let ids = array(&doc, "review_ids").iter().map(|v| string(v).to_owned()).collect::<Vec<_>>();
    assert_eq!(ids.len(), 3);
    assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
    for id in &ids {
        assert_eq!(id.len(), 32);
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    }

    let key_path = out.join("key.json");
    let key_bytes = fs::read(&key_path).unwrap();
    let key = parse(&key_bytes).unwrap();
    assert_eq!(string(&object(&key)["format"]), "panel-key/v1");
    let runs = object(&object(&key)["runs"]);
    assert_eq!(runs.keys().cloned().collect::<Vec<_>>(), ids);
    assert_eq!(runs.values().map(string).collect::<BTreeSet<_>>(), BTreeSet::from(RUNS));

    refused(work.panel("package", &options), "package_exists");
    assert_eq!(fs::read(&key_path).unwrap(), key_bytes);
    assert_eq!(fs::read_to_string(index).unwrap(), wire);
    ids.into_iter().collect()
}

#[test]
fn ac3_only_fresh_random_ids_reach_the_reviewer_and_the_organiser_can_map_them_back() {
    let work = Work::new();
    let first = check_package(&work, "one");
    let second = check_package(&work, "two");
    assert!(first.is_disjoint(&second));
}

/// Without its record a run would leave the report, and the adoption rate would change with it.
#[test]
fn verdicts_of_a_run_without_a_record_refuse_every_action_and_name_the_folder() {
    let work = Work::new();
    let before = work.report();
    let record = work.runs().join("b").join("run-record.json");
    let saved = fs::read(&record).unwrap();
    fs::remove_file(&record).unwrap();
    // A folder with neither file is no run.
    fs::create_dir(work.runs().join("notes")).unwrap();
    let out = work.0.join("package");
    for (command, args) in [
        ("report", vec![]),
        ("package", vec!["--out", out.to_str().unwrap()]),
        ("record", vec!["--run", "a", "--reviewer", "r9", "--verdict", "adopt", "--reason", "other", "--seconds", "1"]),
    ] {
        let output = work.panel(command, &args);
        let error = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(error.contains("\"b\""), "{error}");
        assert!(!error.contains("\"a\"") && !error.contains("notes"), "{error}");
        refused(output, "verdicts_without_record");
    }
    assert!(!out.exists());
    fs::write(&record, saved).unwrap();
    assert_eq!(work.report(), before);
}
