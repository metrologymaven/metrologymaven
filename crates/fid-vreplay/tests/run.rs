//! Acceptance criteria of TRUST.REPLAY.RUN that need no program, on the packages of `fixtures/replay/run`. The labels
//! in `expect.json` are written by hand in the generator there.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{digest_bytes, parse, CValue};
use fid_pkg::reader::PackageReader;
use fid_rep::Outcome;
use fid_types::Digest;
use fid_vreplay::compare::Rep1;
use fid_vreplay::kart::{artifact_filename, OfflineArtifactSource, Origin};
use fid_vreplay::run::{run, Options, Replayed};
use fid_vreplay::select::{MemberInfo, PackageError, PackageView, SelectError};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

struct Reader(PackageReader<Cursor<Vec<u8>>>);

impl PackageView for Reader {
    fn evidence_tier(&self) -> String {
        self.0.manifest().evidence_tier.as_str().to_string()
    }
    fn kernel_manifest_digest(&self) -> Digest {
        self.0.manifest().kernel_manifest_digest
    }
    fn members(&self) -> Vec<MemberInfo> {
        let info = |m: &fid_pkg::Member| MemberInfo { path: m.path.as_str().to_string(), sha256: m.sha256 };
        self.0.manifest().members.iter().map(info).collect()
    }
    fn read_member(&mut self, path: &str, max_bytes: u64) -> Result<Option<Vec<u8>>, PackageError> {
        let error = |e: fid_pkg::reader::ReadError| PackageError { code: e.code().to_string(), detail: e.to_string() };
        self.0.read_member(path, max_bytes).map_err(error)
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(name)
}

fn open(path: &str) -> Reader {
    Reader(PackageReader::open(Cursor::new(std::fs::read(fixture(path)).unwrap())).unwrap())
}

fn nowhere() -> OfflineArtifactSource {
    OfflineArtifactSource::with_dirs(None, None)
}

fn replay(name: &str, options: Options) -> Replayed {
    let mut pkg = open(&format!("replay/run/{name}.zip"));
    run(&mut pkg, &nowhere(), &Rep1::embedded().unwrap(), &options).unwrap()
}

type Row = (String, String, Option<String>, Option<String>);

fn rows(r: &Replayed) -> Vec<Row> {
    let row = |r: &fid_vreplay::compare::ResultOutcome| {
        let reason = r.reason.as_ref().map(|r| r.to_wire());
        (r.record_id.clone(), r.outcome.as_str().to_string(), reason, r.first_diff.map(|f| f.as_str().to_string()))
    };
    r.package.results.iter().map(row).collect()
}

/// The labels of a case.
fn labels(case: &str) -> Vec<Row> {
    let CValue::Obj(all) = parse(&std::fs::read(fixture("replay/run/expect.json")).unwrap()).unwrap() else { panic!() };
    let CValue::Arr(rows) = &all[case] else { panic!("{case}") };
    let row = |r: &CValue| {
        let CValue::Obj(r) = r else { panic!() };
        let get = |k: &str| match &r[k] {
            CValue::Str(s) => Some(s.clone()),
            _ => None,
        };
        (get("record").unwrap(), get("outcome").unwrap(), get("reason"), get("first_diff"))
    };
    rows.iter().map(row).collect()
}

fn as_labelled(case: &str) -> Replayed {
    let r = replay(case, Options::default());
    assert_eq!(rows(&r), labels(case), "{case}");
    r
}

fn kernel_digest() -> Digest {
    Digest::from_bytes(digest_bytes(&std::fs::read(fixture("replay/run/kernel-run.wasm")).unwrap()).0)
}

#[test]
fn ac1_the_results_come_out_as_packaged() {
    let r = as_labelled("points");
    assert_eq!(r.package.outcome, Outcome::Identical);
    assert_eq!((r.package.results.len(), r.calls, r.calls_same), (3, 3, 3));
    assert_eq!(r.kernel, Some((kernel_digest(), Origin::Package)));
    assert!(r.package.rep1_production);
}

/// The same package as in AC-1 without the kernel, and then with a store that has it.
#[test]
fn the_kernel_can_come_from_a_folder() {
    let r = as_labelled("no-kernel");
    assert_eq!((r.kernel, r.calls), (None, 0));
    // WebAssembly has no temporary folder and no process number.
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("fid-vreplay-run");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(fixture("replay/run/kernel-run.wasm"), dir.join(artifact_filename(&kernel_digest()))).unwrap();
    let rep1 = Rep1::embedded().unwrap();
    for (source, origin) in [
        (OfflineArtifactSource::with_dirs(Some(dir.clone()), None), Origin::Bundled),
        (OfflineArtifactSource::with_dirs(None, Some(dir.clone())), Origin::Cache),
    ] {
        let r = run(&mut open("replay/run/no-kernel.zip"), &source, &rep1, &Options::default()).unwrap();
        assert_eq!((r.package.outcome, r.kernel), (Outcome::Identical, Some((kernel_digest(), origin))));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn ac2_a_changed_value_is_divergent() {
    let r = as_labelled("tampered-value");
    assert_eq!(r.package.outcome, Outcome::Divergent);
    assert_eq!(r.calls_same, 3, "the journal was not changed");
}

#[test]
fn every_computed_part_of_a_record_is_compared() {
    let r = as_labelled("claims");
    let detail =
        |id: &str| r.details[r.package.results.iter().position(|r| r.record_id == id).unwrap()].clone().unwrap();
    assert!(detail("journal").contains("another output") && detail("after").contains("another output"));
    // What went wrong as well is still said.
    assert!(detail("late").contains("sandbox.trap"), "{}", detail("late"));
    assert_eq!(r.calls - r.calls_same, 2);
}

#[test]
fn ac3_a_trap_takes_only_what_depends_on_it() {
    let r = as_labelled("trap");
    assert!(matches!(r.package.outcome, Outcome::NotReplayable(_)));
    assert!(r.details[1].as_ref().unwrap().contains("unreachable"), "{:?}", r.details);
}

#[test]
fn what_cannot_be_judged_is_never_accepted() {
    let r = as_labelled("limits");
    assert!(matches!(r.package.outcome, Outcome::NotReplayable(_)));
}

#[test]
fn ac4_without_time_nothing_is_replayed() {
    let r = replay("points", Options { time_budget: Some(Duration::ZERO), ..Options::default() });
    assert_eq!(r.package.results.len(), 3);
    for row in rows(&r) {
        assert_eq!((row.1.as_str(), row.2.as_deref()), ("NOT_REPLAYABLE", Some("NOT_REPLAYABLE:BUDGET")));
    }
}

/// A call that never ends takes the rest of the time, and what was compared before stays.
#[test]
fn ac4_the_report_is_partial_when_the_time_is_over() {
    let start = Instant::now();
    let r = replay("spin", Options { time_budget: Some(Duration::from_millis(1500)), ..Options::default() });
    assert_eq!(rows(&r), labels("spin"));
    assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
}

/// The clock moves on by a second at each look, so the call that never ends takes the rest on every machine.
#[test]
fn ac4_with_a_given_clock() {
    static NOW: AtomicU64 = AtomicU64::new(0);
    let clock = || Duration::from_secs(NOW.fetch_add(1, Ordering::SeqCst));
    let r = replay(
        "spin",
        Options { time_budget: Some(Duration::from_secs(60)), clock: Some(clock), ..Options::default() },
    );
    assert_eq!(rows(&r), labels("spin"));
}

#[test]
fn a_kernel_without_memory_is_a_sandbox_error() {
    let r = replay("points", Options { memory_limit: Some(65536), ..Options::default() });
    for row in rows(&r) {
        assert_eq!(row.2.as_deref(), Some("NOT_REPLAYABLE:SANDBOX_memory_limit"));
    }
}

/// The outputs that later calls need, and the inputs of one call, are limited.
#[test]
fn large_data_is_a_reason_and_no_crash() {
    let reasons = |options| rows(&replay("trap", options)).into_iter().map(|r| r.2).collect::<Vec<_>>();
    let small = reasons(Options { max_kept_bytes: Some(100), ..Options::default() });
    let too_large = Some("NOT_REPLAYABLE:OUTPUTS_TOO_LARGE".to_string());
    // Only the output of the first call is needed again.
    assert_eq!((&small[0], &small[3], &small[4]), (&too_large, &None, &too_large));
    // One input fits, two do not.
    let two = reasons(Options { max_input_bytes: Some(400), ..Options::default() });
    assert_eq!((&two[0], two[5].as_deref()), (&None, Some("NOT_REPLAYABLE:INPUT_TOO_LARGE")));
    let small = reasons(Options { max_input_bytes: Some(100), ..Options::default() });
    assert!(small.iter().all(|r| r.as_deref() == Some("NOT_REPLAYABLE:INPUT_TOO_LARGE")), "{small:?}");
}

/// Without time not even the inputs are read.
#[test]
fn no_time_means_no_work() {
    struct Counted(Reader, usize);
    impl PackageView for Counted {
        fn evidence_tier(&self) -> String {
            self.0.evidence_tier()
        }
        fn kernel_manifest_digest(&self) -> Digest {
            self.0.kernel_manifest_digest()
        }
        fn members(&self) -> Vec<MemberInfo> {
            self.0.members()
        }
        fn read_member(&mut self, path: &str, max_bytes: u64) -> Result<Option<Vec<u8>>, PackageError> {
            self.1 += usize::from(path.starts_with("points/"));
            self.0.read_member(path, max_bytes)
        }
    }
    let rep1 = Rep1::embedded().unwrap();
    for (budget, reads) in [(Some(Duration::ZERO), 0), (None, 3)] {
        let mut pkg = Counted(open("replay/run/points.zip"), 0);
        run(&mut pkg, &nowhere(), &rep1, &Options { time_budget: budget, ..Options::default() }).unwrap();
        assert_eq!(pkg.1, reads);
    }
}

/// Changes one member behind the reader's back, as a package that was built with it would have it.
struct Changed(Reader, &'static str, fn(String) -> String);

impl PackageView for Changed {
    fn evidence_tier(&self) -> String {
        self.0.evidence_tier()
    }
    fn kernel_manifest_digest(&self) -> Digest {
        self.0.kernel_manifest_digest()
    }
    fn members(&self) -> Vec<MemberInfo> {
        self.0.members()
    }
    fn read_member(&mut self, path: &str, max_bytes: u64) -> Result<Option<Vec<u8>>, PackageError> {
        let bytes = self.0.read_member(path, max_bytes)?;
        Ok(match bytes {
            Some(b) if path == self.1 => Some(self.2(String::from_utf8(b).unwrap()).into_bytes()),
            b => b,
        })
    }
}

#[test]
fn a_record_that_cannot_be_read_ends_the_run() {
    let changes: [fn(String) -> String; 5] = [
        |s| s.replacen("UEC-2", "UEC-9", 1),
        |s| s.replacen("CONFORMS", "FINE", 1),
        |s| s.replacen("\"value\":\"0x", "\"value\":\"0y", 1),
        |s| s.replacen("\"class\":\"UEC-2\",", "", 1),
        |s| s.replacen("\"rule\":", "\"ruler\":", 1),
    ];
    for change in changes {
        let mut pkg = Changed(open("replay/run/points.zip"), "results/records.json", change);
        let e = run(&mut pkg, &nowhere(), &Rep1::embedded().unwrap(), &Options::default()).unwrap_err();
        assert!(matches!(&e, SelectError::Malformed { reason: "record_fields", .. }), "{e}");
    }
}

/// The manifest of the kernel can say much, and its text would stand beside every result.
#[test]
fn a_long_version_is_not_repeated() {
    let long = |s: String| s.replacen("\"semver\":\"0.1.0\"", &format!("\"semver\":\"{}\"", "9".repeat(1 << 20)), 1);
    let manifest = |change: fn(String) -> String| {
        let mut pkg = Changed(open("replay/run/no-kernel.zip"), "kernel/manifest.json", change);
        let bytes = pkg.read_member("kernel/manifest.json", u64::MAX).unwrap().unwrap();
        fid_vreplay::kart::KernelManifest::parse(&bytes)
    };
    assert!(manifest(|s| s).is_ok());
    assert!(manifest(long).unwrap_err().to_string().len() < 200);
}

/// The golden package names a kernel that nobody has.
#[test]
fn a_kernel_that_is_nowhere_is_said() {
    let r = run(&mut open("pkg/golden/points.zip"), &nowhere(), &Rep1::embedded().unwrap(), &Options::default());
    for row in rows(&r.unwrap()) {
        assert_eq!(row.2.as_deref(), Some("NOT_REPLAYABLE:KERNEL_UNAVAILABLE"));
    }
    let why = replay("no-kernel", Options::default()).details[0].clone().unwrap();
    assert!(why.contains("not found in package, bundled dir, or local cache"), "{why}");
}
