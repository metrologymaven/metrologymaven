//! UNC.RDL.FREEZE.CMD against `fixtures/rdl/freeze/`, whose release file was computed without this
//! crate. The commands on the bus are tested in `fid-compose`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_rdl::freeze::{
    freeze_release, is_candidate_name, replay, show_release, FreezeCtx, FreezeError, FreezeEvent, FreezeInputs,
    FreezeJournal, FreezeParams, FrozenReleases, ShowReleaseCtx, ShowReleaseParams, Standing,
};
use fid_rdl::selftest::ReleaseFiles;
use fid_rdl::{input_path, record_path, RdlRelease, RELEASE_FILE};
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const NAME: &str = "rdl-release-0.0.0-fixture.1";
const LINE: &str = "rdl:G/fit.line.ls/basic/0001";

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rdl")
}

fn read(rel: &str) -> Vec<u8> {
    std::fs::read(fixtures().join(rel)).unwrap()
}

/// The release directory of the fixtures, with files replaced (`Some`) or taken away (`None`).
#[derive(Default)]
struct Dir(BTreeMap<String, Option<Vec<u8>>>);

impl ReleaseFiles for Dir {
    fn read(&self, path: &str, limit: usize) -> Result<Vec<u8>, String> {
        let bytes = match self.0.get(path) {
            Some(changed) => changed.clone().ok_or("missing")?,
            None => std::fs::read(fixtures().join("freeze/release").join(path)).map_err(|_| "missing")?,
        };
        assert!(bytes.len() <= limit);
        Ok(bytes)
    }
}

#[derive(Default)]
struct Journal {
    events: Vec<FreezeEvent>,
    down: bool,
}

impl FreezeJournal for Journal {
    fn commit(&mut self, event: &FreezeEvent) -> Result<(), String> {
        if self.down {
            return Err("disk".into());
        }
        self.events.push(event.clone());
        Ok(())
    }
}

/// Every answer comes with the events that were committed.
struct World {
    human: bool,
    files: Dir,
    frozen: FrozenReleases,
    supplied: Vec<String>,
    journal: Journal,
}

fn world() -> World {
    World {
        human: true,
        files: Dir::default(),
        frozen: FrozenReleases::default(),
        supplied: Vec::new(),
        journal: Journal::default(),
    }
}

fn never() -> bool {
    false
}

impl World {
    fn inputs(&self, selection: &[u8]) -> FreezeInputs<'_> {
        FreezeInputs {
            files: &self.files,
            selection: selection.to_vec(),
            frozen: &self.frozen,
            supplied: self.supplied.clone(),
            cancelled: &never,
        }
    }

    fn freeze(&mut self, name: &str, selection: &[u8]) -> Result<(String, u32), FreezeError> {
        let mut journal = std::mem::take(&mut self.journal);
        let mut ctx = FreezeCtx { human: self.human, inputs: self.inputs(selection), journal: &mut journal };
        let params = FreezeParams { name: name.into(), from: "root:in/r".into(), select: "root:in/s.txt".into() };
        let done = freeze_release(&mut ctx, params);
        self.journal = journal;
        done.map(|r| (r.suite_digest, r.count))
    }

    fn refused(&mut self, name: &str, selection: &[u8]) -> FreezeError {
        let e = self.freeze(name, selection).unwrap_err();
        assert!(self.journal.events.is_empty(), "{e}");
        e
    }
}

fn selection() -> Vec<u8> {
    read("freeze/sel_v0.txt")
}

fn suite_digest() -> String {
    let text = String::from_utf8(read("freeze/digests.txt")).unwrap();
    text.lines().find_map(|l| l.strip_prefix("suite_digest")).unwrap().trim().to_owned()
}

/// AC-1: one event with the release that was computed without this crate.
#[test]
fn ac1_the_event_has_the_release_file() {
    let mut w = world();
    assert_eq!(w.freeze(NAME, &selection()), Ok((suite_digest(), 5)));
    let [event] = w.journal.events.as_slice() else { panic!() };
    assert_eq!(event.release.canonical_bytes().unwrap(), read("freeze/release/release.json"));
    assert_eq!((event.source.0.as_str(), event.source.1.as_str()), (NAME, suite_digest().as_str()));
    // A part of a reviewed directory, under a name of its own.
    let mut w = world();
    let (digest, count) = w.freeze("rdl-release-1.0.0", format!("{LINE}\n").as_bytes()).unwrap();
    assert_eq!(count, 1);
    assert_ne!(digest, suite_digest());
}

/// AC-2: a name is used once, whatever its upper and lower case, and also if the program or the host
/// has it.
#[test]
fn ac2_a_name_is_used_once() {
    let mut w = world();
    w.freeze(NAME, &selection()).unwrap();
    let event = w.journal.events.remove(0);
    w.frozen.apply(event.clone()).unwrap();
    let before = w.frozen.clone();
    for name in [NAME, "rdl-release-0.0.0-FIXTURE.1"] {
        for ids in [selection(), format!("{LINE}\n").into_bytes()] {
            assert_eq!(w.refused(name, &ids), FreezeError::ReleaseExists { name: name.into() });
        }
    }
    assert_eq!(w.frozen, before);
    assert_eq!(w.frozen.apply(event).unwrap_err().code(), "bad_event");
    let mut w = world();
    w.supplied = vec!["rdl-release-3.0.0-RC.1".into()];
    assert_eq!(w.refused("rdl-release-3.0.0-rc.1", &selection()).code(), "release_exists");
}

/// AC-3: the error names the data set, and nothing is stored.
#[test]
fn ac3_what_cannot_be_frozen_is_named() {
    let with = |id: &str| [selection(), format!("{id}\n").into_bytes()].concat();
    let blind = "rdl:B/fit.plane.mz/sealed/0001";
    let e = world().refused(NAME, &with(blind));
    assert_eq!((e.code(), e.to_string().contains(blind)), ("blind_not_allowed", true));
    let missing = "rdl:G/fit.line.ls/basic/0002";
    let e = world().refused(NAME, &with(missing));
    assert_eq!((e.code(), e.to_string().contains(missing)), ("dataset_not_found", true));
    assert_eq!(world().refused(NAME, b"\n").code(), "selection_empty");
    assert_eq!(world().refused(NAME, b"# all\n").code(), "selection_invalid");

    // A directory somebody wrote by hand, with the right digests of a record nobody has checked.
    let release = RdlRelease::from_json(&read("freeze/release/release.json")).unwrap();
    let old = *release.members().find(|(id, _)| *id == LINE).unwrap().1;
    let text = String::from_utf8(read(&format!("freeze/release/{}", record_path(&old)))).unwrap();
    let sha = |b: &[u8]| Digest::from_bytes(fid_canon::digest_bytes(b).0);
    let open = text.replacen("\"agree\"", "\"disagree\"", 1);
    assert_ne!(open, text);
    let new = sha(open.as_bytes());
    let mut file = String::from_utf8(read("freeze/release/release.json")).unwrap();
    file = file.replace(old.as_str(), new.as_str());
    let suite = release.suite_digest().as_str();
    let covered = file.replace(&format!(r#","suite_digest":"{suite}""#), "");
    file = file.replace(suite, sha(covered.as_bytes()).as_str());
    let mut w = world();
    w.files.0.insert(RELEASE_FILE.into(), Some(file.into_bytes()));
    w.files.0.insert(record_path(&new), Some(open.into_bytes()));
    let e = w.refused(NAME, &selection());
    assert_eq!((e.code(), e.to_string().contains(LINE)), ("cross_check_open", true), "{e}");
    // The rest of that directory is in order.
    w.freeze("rdl-release-1.0.0", b"rdl:G/fit.circle.ls/basic/0001\n").unwrap();
}

/// Points or a record that are missing or changed stop the freeze, but only if they were selected.
#[test]
fn every_selected_file_is_checked() {
    let release = RdlRelease::from_json(&read("freeze/release/release.json")).unwrap();
    let digest = release.members().find(|(id, _)| *id == LINE).unwrap().1;
    let record = record_path(digest);
    let points =
        input_path(&release.open_record(LINE, &read(&format!("freeze/release/{record}"))).unwrap().inputs()[0].digest);
    for (path, content, code) in [
        (&record, None, "file_unreadable"),
        (&record, Some(b"{}".to_vec()), "record_mismatch"),
        (&points, None, "file_unreadable"),
        (&points, Some(b"{}".to_vec()), "input_mismatch"),
    ] {
        let mut w = world();
        w.files.0.insert(path.clone(), content);
        let e = w.refused(NAME, &selection());
        assert_eq!(e.code(), code, "{e}");
        assert!(e.to_string().contains(LINE) || e.to_string().contains(path.as_str()), "{e}");
        w.freeze(NAME, b"rdl:G/fit.circle.ls/basic/0001\n").unwrap();
    }
    let mut w = world();
    w.files.0.insert(RELEASE_FILE.into(), None);
    assert_eq!(w.refused(NAME, &selection()).code(), "file_unreadable");
}

/// AC-4, the part of the command: whoever is no person gets nothing done.
#[test]
fn ac4_only_a_person_freezes() {
    let mut w = world();
    w.human = false;
    assert_eq!(w.refused(NAME, &selection()), FreezeError::PrincipalNotHuman);
}

/// REQ-006: the name of a candidate says that nobody approved it.
#[test]
fn a_candidate_is_not_frozen_under_its_name() {
    for name in ["rdl-release-0.1.0-candidate.1", "rdl-release-0.1.0-Candidate", "rdl-release-0.1.0-rc.candidate-2"] {
        assert!(is_candidate_name(name), "{name}");
        assert_eq!(world().refused(name, &selection()), FreezeError::CandidateName);
    }
    assert!(!is_candidate_name("rdl-release-0.1.0") && !is_candidate_name(NAME));
    assert_eq!(world().refused("release-1", &selection()).code(), "invalid_name");
}

#[test]
fn a_stopped_command_and_a_journal_that_is_down_store_nothing() {
    let left = Cell::new(2);
    let stop = || left.replace(left.get() - 1) == 0;
    let w = world();
    let mut journal = Journal::default();
    let inputs = FreezeInputs { cancelled: &stop, ..w.inputs(&selection()) };
    let params = FreezeParams { name: NAME.into(), from: String::new(), select: String::new() };
    let mut ctx = FreezeCtx { human: true, inputs, journal: &mut journal };
    assert_eq!(freeze_release(&mut ctx, params), Err(FreezeError::Cancelled));
    assert!(journal.events.is_empty());
    let mut w = world();
    w.journal.down = true;
    assert_eq!(w.refused(NAME, &selection()).code(), "journal_failed");
}

/// AC-5: the event reads back to the byte and replays to the same.
#[test]
fn ac5_replay_is_identical() {
    let mut w = world();
    w.freeze(NAME, &selection()).unwrap();
    let event = &w.journal.events[0];
    let bytes = fid_canon::to_canonical_bytes(&event.to_value()).unwrap();
    let back = FreezeEvent::from_value(&fid_canon::parse(&bytes).unwrap()).unwrap();
    assert_eq!(&back, event);
    assert_eq!(replay(&back, &w.inputs(&selection())), ReplayOutcome::Identical);
    assert_eq!(replay(&back, &w.inputs(&read("freeze/sel_shuffled.txt"))), ReplayOutcome::Identical);
    assert_eq!(replay(&back, &w.inputs(format!("{LINE}\n").as_bytes())), ReplayOutcome::Divergent);
    assert_eq!(replay(&back, &w.inputs(b"")), ReplayOutcome::NotReplayable);

    // An event that was changed is no event.
    let text = String::from_utf8(bytes).unwrap();
    for (from, to) in [
        ("basic/0001", "basic/0002"),
        ("rdl-freeze/v1", "rdl-freeze/v2"),
        ("\"schema\":\"rdl-freeze/v1\"", "\"schema\":\"rdl-freeze/v1\",\"x\":1"),
        ("fixture.1", "candidate.1"),
        ("\"source\":{", "\"source\":{\"by\":\"me\","),
    ] {
        assert!(text.contains(from), "{from}");
        let changed = fid_canon::parse(text.replacen(from, to, 1).as_bytes()).unwrap();
        assert!(FreezeEvent::from_value(&changed).is_err(), "{to}");
    }
    assert!(FreezeEvent::from_value(&CValue::Null).is_err());
}

/// REQ-005: whoever reads a release learns whether a person froze it.
#[test]
fn show_says_what_stands_behind_a_release() {
    let mut w = world();
    w.freeze(NAME, &selection()).unwrap();
    w.frozen.apply(w.journal.events.remove(0)).unwrap();
    let show = |frozen: &FrozenReleases, supplied: Option<&RdlRelease>, name: &str| {
        let ctx = ShowReleaseCtx { frozen, supplied: supplied.cloned() };
        show_release(&ctx, ShowReleaseParams { name: name.into() })
    };
    let shown = show(&w.frozen, None, NAME).unwrap();
    assert_eq!(shown.standing, Standing::Frozen);
    assert_eq!(shown.release.canonical_bytes().unwrap(), read("freeze/release/release.json"));
    let none = FrozenReleases::default();
    assert_eq!(show(&none, Some(&shown.release), NAME).unwrap().standing, Standing::Supplied);
    for name in ["rdl-release-0.0.0-FIXTURE.1", "rdl-release-1.0.0"] {
        assert_eq!(show(&w.frozen, None, name), Err(FreezeError::ReleaseNotFound { name: name.into() }));
    }
}
