//! TRUST.REPLAY.RUN AC-6 to AC-8 on the packages of `fixtures/replay/value`, whose labels are written by hand in the
//! generator there. What the values of the application look like is tested in `fid-fit-cmd` and `fid-compose`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{digest_bytes, parse, CValue};
use fid_pkg::reader::PackageReader;
use fid_types::Digest;
use fid_vreplay::compare::Rep1;
use fid_vreplay::kart::{OfflineArtifactSource, Origin};
use fid_vreplay::run::{run, run_values, value_outcome, Options, Replayed, VALUES_BEHIND};
use fid_vreplay::select::{MemberInfo, PackageError, PackageView};
use fid_vreplay::value::{Answer, Reason};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Duration;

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
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/replay/value").join(name)
}

fn open(name: &str) -> Reader {
    let bytes = std::fs::read(fixture(&format!("{name}.zip"))).unwrap();
    Reader(PackageReader::open(Cursor::new(bytes)).unwrap())
}

fn replay(name: &str, options: &Options, kernel: Option<&[u8]>) -> Replayed {
    let (source, rep1) = (OfflineArtifactSource::with_dirs(None, None), Rep1::embedded().unwrap());
    match kernel {
        None => run(&mut open(name), &source, &rep1, options).unwrap(),
        Some(k) => run_values(&mut open(name), &source, &rep1, options, Some(k)).unwrap(),
    }
}

/// Outcome, reason and first difference of the one value.
fn said(r: &Replayed) -> (String, Option<String>, Option<String>) {
    let values = &r.values.as_ref().unwrap().values;
    assert_eq!(values.len(), 1);
    let (reason, first) = match &values[0].answer {
        Answer::Cannot(why) => (Some(why.code().to_string()), None),
        Answer::Other { what } | Answer::Contradiction { what } => (None, Some(what.clone())),
        Answer::Same { .. } => (None, None),
    };
    (value_outcome(&values[0]).as_str().to_string(), reason, first)
}

fn text(o: &CValue, key: &str) -> Option<String> {
    let CValue::Obj(o) = o else { panic!() };
    match &o[key] {
        CValue::Str(s) => Some(s.clone()),
        _ => None,
    }
}

#[test]
fn every_package_is_judged_as_labelled() {
    let CValue::Obj(labels) = parse(&std::fs::read(fixture("expect.json")).unwrap()).unwrap() else { panic!() };
    let kernel = std::fs::read(fixture("answer.wasm")).unwrap();
    let digest = Digest::from_bytes(digest_bytes(&kernel).0);
    assert!(labels.len() >= 8);
    for (name, label) in &labels {
        let r = replay(name, &Options::default(), None);
        assert_eq!(Some(r.package.outcome.as_str().to_string()), text(label, "package"), "{name}");
        let want = (text(label, "value").unwrap(), text(label, "reason"), text(label, "first_diff"));
        assert_eq!(said(&r), want, "{name}");
        let named = !name.starts_with("unnamed");
        assert_eq!(r.kernel, named.then_some((digest, Origin::Package)), "{name}");

        let CValue::Obj(label) = label else { panic!() };
        let Some(CValue::Arr(trial)) = label.get("trial") else { continue };
        let r = replay(name, &Options::default(), Some(&kernel));
        assert_eq!(r.package.outcome.as_str(), "NOT_REPLAYABLE", "{name}: a trial neither praises nor blames");
        assert_eq!(r.kernel, Some((digest, Origin::Given)));
        let (outcome, _, first) = said(&r);
        let first = first.map_or(CValue::Null, CValue::Str);
        assert_eq!(trial, &[CValue::Str(outcome), first], "{name}");
    }
}

/// A record is not judged by the values behind it, and says so.
#[test]
fn records_are_not_judged() {
    let r = replay("with-record", &Options::default(), None);
    let [record] = &r.package.results[..] else { panic!() };
    assert_eq!((record.record_id.as_str(), record.outcome.as_str()), ("hole-1", "NOT_REPLAYABLE"));
    assert_eq!(record.reason.as_ref().unwrap().to_wire(), format!("NOT_REPLAYABLE:{VALUES_BEHIND}"));
}

/// The later entry is named, and the value itself is what the kernel gave.
#[test]
fn a_later_value_is_named() {
    for name in ["later", "later-fitted", "later-run-stage", "later-together"] {
        let r = replay(name, &Options::default(), None);
        let values = r.values.unwrap();
        assert_eq!(values.values[0].later, values.until, "{name}");
        assert!(values.until.is_some() && matches!(values.values[0].answer, Answer::Same { .. }), "{name}");
    }
}

/// A step after the value that cannot be read is named: the package does not show what it did to the value.
#[test]
fn a_later_step_without_its_record_is_named() {
    for (name, changed) in [("later-removed", false), ("later-salted", true)] {
        let values = replay(name, &Options::default(), None).values.unwrap();
        let entry = values.until.unwrap();
        assert_eq!(values.values[0].answer, Answer::Cannot(Reason::LaterUnread { entry, changed }), "{name}");
        assert_eq!((values.values[0].later, values.unread), (None, 1), "{name}");
    }
}

/// No time: nothing is calculated, and nothing is said against the value.
#[test]
fn the_time_can_be_over() {
    let options = Options { time_budget: Some(Duration::ZERO), ..Options::default() };
    let r = replay("changed", &options, None);
    assert!(matches!(&r.values.unwrap().values[0].answer, Answer::Cannot(Reason::Late)));
    assert_eq!((r.package.outcome.as_str(), r.calls), ("NOT_REPLAYABLE", 0));
}

/// Something that is no kernel says nothing about the value.
#[test]
fn a_given_file_that_is_no_kernel() {
    let r = replay("same", &Options::default(), Some(b"not a module"));
    let (outcome, reason, _) = said(&r);
    assert_eq!((outcome.as_str(), reason.as_deref()), ("NOT_REPLAYABLE", Some("KERNEL")));
}
