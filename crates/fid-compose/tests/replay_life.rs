//! Replay of projects that the program itself has made, saved under another name and opened again (spec
//! node CORE.RPL.EXEC.REPORT, AC-13). Nothing runs their first entries again; they are compared.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue, MAX_DEPTH};
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_journal::append::{AppendRequest, Journal};
use fid_journal::{
    AiAssistance, CommandDraft, DraftBody, EntryDraft, Field, HeaderBody, OutputDigest, PrincipalDraft, ReplayRecord,
    SessionInfo,
};
use fid_project::lifecycle::{IdentityRecord, SavedAsRecord, SourceRef};
use fid_project::Uuid;
use fid_replay::run::{ReplayEntry, Span, SpanSource, StoreSpanSource};
use fid_store::{OpenMode, ProjectLocation, Store};
use fid_surface::Outcome;
use fid_types::SideEffect;
use std::path::{Path, PathBuf};

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn lab(name: &str) -> std::path::PathBuf {
    let base = temp_dir(name);
    std::fs::create_dir(base.join("in")).unwrap();
    base
}

fn session(base: &Path, open: Option<(&str, OpenMode)>) -> Track {
    let root = |id: &str, kind: &str, path: &Path| {
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(path.to_str().unwrap()))])
    };
    let roots = [root("work", "export", base), root("src", "import", &base.join("in"))];
    let roots = Roots::from_value(&CValue::Arr(roots.to_vec())).unwrap();
    let mut h = host(plain_host(), PortKind::Cli, roots);
    if let Some((name, mode)) = open {
        h.open_project(ProjectRef::Handle(format!("root:work/{name}")), mode).unwrap();
    }
    tracker(h.into_transport())
}

fn run(t: &mut Track, command: &str, params: &[(&str, CValue)]) -> CValue {
    let e = send(t, command, obj(params));
    assert_eq!(e.outcome, Outcome::Committed, "{command}: {e:?}");
    e.result.unwrap_or(CValue::Null)
}

fn at(v: &CValue, path: &[&str]) -> String {
    text_at(v, path).unwrap_or_else(|| panic!("no {path:?} in {v:?}"))
}

fn list(v: &CValue, key: &str) -> Vec<CValue> {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    let CValue::Arr(items) = &o[key] else { panic!("{v:?}") };
    items.clone()
}

/// Opened again for reading and replayed.
fn replay(base: &Path, name: &str, params: &[(&str, CValue)]) -> CValue {
    let e = send(&mut session(base, Some((name, OpenMode::Read))), "journal.replay_exact@1", obj(params));
    assert_eq!(e.outcome, Outcome::Computed, "{e:?}");
    e.result.unwrap()
}

fn cloud(t: &mut Track, name: &str, x: f64) -> String {
    let row = |i: u32| {
        let a = f64::from(i) * 0.26;
        CValue::Arr([x + 0.01 * a.cos(), 0.01 * a.sin(), 1e-7 * f64::from(i % 3)].map(CValue::Num).to_vec())
    };
    let points = CValue::Arr((0..24).map(row).collect());
    at(&run(t, "geo.create_point_set@1", &[("name", s(name)), ("points", points)]), &["element"])
}

/// `p` is created, imported into, fitted and saved as `q`, and both go on after that.
fn projects(base: &Path) {
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf/component.3mf"),
        base.join("in/component.3mf"),
    )
    .unwrap();
    run(&mut session(base, None), "project.create_project@1", &[("target", s("root:work/p")), ("label", s("Housing"))]);
    let mut t = session(base, Some(("p", OpenMode::Write)));
    run(&mut t, "import.mesh_3mf@1", &[("source", s("root:src/component.3mf"))]);
    let ring = cloud(&mut t, "ring", 0.0);
    run(&mut t, "fit.ls_circle3@1", &[("element", s(&ring)), ("name", s("bore"))]);
    run(&mut t, "project.save_project_as@1", &[("target", s("root:work/q")), ("label", s("Copy"))]);
    cloud(&mut t, "later", 0.1);
    let closed = send(&mut t, "project.close_project@1", obj(&[]));
    assert_eq!(closed.outcome, Outcome::Computed, "{closed:?}");
    drop(t);
    let mut t = session(base, Some(("q", OpenMode::Write)));
    let other = cloud(&mut t, "in the copy", 0.2);
    run(&mut t, "fit.ls_circle3@1", &[("element", s(&other)), ("name", s("second"))]);
}

/// AC-13: the source and its copy replay to the same bits, and the entries that made them are named as
/// compared and not as carried out.
#[test]
fn projects_of_the_program_and_their_copies_replay() {
    let base = lab("replay-life");
    projects(&base);
    let kinds = |report: &CValue, key: &str| -> Vec<String> {
        list(report, key).iter().map(|i| format!("{} {}", at(i, &["seq"]), at(i, &["kind"]))).collect()
    };
    let words = |report: &CValue| format!("{:?}", list(report, "does_not_show"));
    let source = replay(&base, "p", &[]);
    assert_eq!(at(&source, &["aggregate"]), "IDENTICAL", "{source:?}");
    let made = ["2 project.create_project@1", "7 project.save_project_as@1"];
    assert_eq!(kinds(&source, "checked"), made, "{source:?}");
    assert_eq!(at(&source, &["counts", "checked"]), "2");
    assert_eq!(at(&source, &["counts", "identical"]), "4");
    let [this] = list(&source, "projects").try_into().unwrap();
    assert_eq!(at(&this, &["from_seq"]), "1");
    assert!(!words(&source).contains("This project is a copy"));

    // The copy was made from the first six entries, and its own begin with a session header.
    let copy = replay(&base, "q", &[]);
    assert_eq!(at(&copy, &["aggregate"]), "IDENTICAL", "{copy:?}");
    let made = ["2 project.create_project@1", "8 project.save_project_as@1"];
    assert_eq!(kinds(&copy, "checked"), made, "{copy:?}");
    assert_eq!(at(&copy, &["counts", "identical"]), "5");
    let [first, second] = list(&copy, "projects").try_into().unwrap();
    assert_eq!(first, this);
    assert_eq!(at(&second, &["from_seq"]), "7");
    assert!(words(&copy).contains("Its own journal starts at entry 7"), "{copy:?}");
    // A part of it, and one that has nothing but the first entries.
    assert_eq!(at(&replay(&base, "q", &[("from_seq", s("8"))]), &["aggregate"]), "IDENTICAL");
    let first = replay(&base, "q", &[("to_seq", s("2"))]);
    assert_eq!(at(&first, &["aggregate"]), "NOT_REPLAYABLE", "{first:?}");
    assert_eq!(at(&first, &["reason"]), "no entry of the span is a change that could be carried out again");
    std::fs::remove_dir_all(&base).unwrap();
}

/// D-077, 6: with one program per command a save-as begins its session. Its entry follows the header of
/// that session, and the copy and the source replay all the same.
#[test]
fn a_save_as_that_begins_its_session_replays() {
    let base = lab("replay-life-first");
    run(&mut session(&base, None), "project.create_project@1", &[("target", s("root:work/p")), ("label", s("A"))]);
    cloud(&mut session(&base, Some(("p", OpenMode::Write))), "ring", 0.0);
    for to in ["root:work/q", "root:work/r"] {
        run(&mut session(&base, Some(("p", OpenMode::Write))), "project.save_project_as@1", &[("target", s(to))]);
    }
    let kinds: Vec<_> = all_headers(&base.join("p")).iter().map(|h| at(h, &["kind"])).collect();
    assert_eq!(kinds, ["session_header", "command"].repeat(4));
    for (project, made) in [("p", "3"), ("q", "2"), ("r", "3")] {
        let report = replay(&base, project, &[]);
        assert_eq!(at(&report, &["aggregate"]), "IDENTICAL", "{project}: {report:?}");
        assert_eq!(at(&report, &["counts", "checked"]), made, "{project}: {report:?}");
    }
    std::fs::remove_dir_all(&base).unwrap();
}

fn entries(dir: &Path) -> Vec<ReplayEntry> {
    let store = Store::open(dir, OpenMode::Read).unwrap();
    let last = all_headers(dir).len() as u64;
    StoreSpanSource::from_store(&store).entries(&Span::new("main", 1, last).unwrap()).unwrap()
}

/// Writes a journal of the entries of `dir` anew into an empty project, each with fitting digests, with
/// `change` made to the draft and the blobs of each.
fn write_anew(dir: &Path, to: &Path, change: impl Fn(&mut EntryDraft, &mut Vec<fid_canon::Digest>, fid_canon::Digest)) {
    drop(Store::create(to).unwrap());
    let source = Store::open(dir, OpenMode::Read).unwrap();
    let mut hashes = std::collections::BTreeMap::new();
    for entry in entries(dir) {
        let (header, payload) = (&entry.header, entry.payload.as_ref().unwrap());
        let value = |f: Field| payload.values.get(&f).cloned();
        let body = match &header.body {
            HeaderBody::SessionHeader(info) => DraftBody::SessionHeader(SessionInfo::clone(info)),
            HeaderBody::Command(c) => DraftBody::Command(CommandDraft {
                id: c.id.clone(),
                major: c.major,
                class: c.class,
                determinism: c.determinism,
                seed: c.seed,
                args: value(Field::Args).unwrap(),
                events: list(&obj(&[("e", value(Field::Events).unwrap())]), "e"),
                inputs: vec![],
                consumed_r1: vec![],
                outputs: c.outputs.clone(),
                algorithms: c.algorithms.clone(),
                event_sources: c.event_sources.clone().unwrap_or_default(),
                replay: value(Field::Replay).map(|r| Box::new(ReplayRecord::from_value(&r).unwrap())),
            }),
            other => panic!("{other:?}"),
        };
        let mut draft = EntryDraft {
            stream: "record".into(),
            branch: "main".into(),
            logical_parent: header.logical_parent.map(|p| hashes[&p.0]),
            time: header.time.clone(),
            principal: PrincipalDraft {
                kind: header.principal.kind,
                identity: value(Field::Identity).unwrap(),
                on_behalf_of: None,
            },
            ai_assistance: AiAssistance::None,
            manifests: header.manifests,
            reason: None,
            human_assertion: None,
            agent_coedited: false,
            promoted: None,
            body,
        };
        let (location, lock) = ProjectLocation::open(to, OpenMode::Write).unwrap();
        let journal = Journal::open(location, lock.unwrap(), "record").unwrap();
        let tail = journal.tail().unwrap().map_or(fid_journal::GENESIS_PREV, |t| t.hash);
        let mut blobs = Vec::new();
        if let DraftBody::Command(c) = &draft.body {
            let events: Vec<_> =
                c.events.iter().map(|e| fid_bus::handler::Event::from_value(e.clone()).unwrap()).collect();
            blobs = fid_bus::pipeline::project_blob_refs(&events).unwrap();
            if c.id.starts_with("project.") {
                blobs.extend(c.outputs.iter().map(|out| out.digest));
            }
        }
        change(&mut draft, &mut blobs, tail);
        let target = fid_store::cas::BlobStore::open(&to.join("blobs")).unwrap();
        let kept = value(Field::Replay).map(|r| ReplayRecord::from_value(&r).unwrap().blobs()).unwrap_or_default();
        for blob in blobs.iter().copied().chain(kept.into_iter().map(fid_canon::Digest)) {
            let digest = fid_types::Digest::from_bytes(blob.0);
            if !target.has_blob(&digest).unwrap() {
                target.carry(source.blobs(), &digest).unwrap();
            }
        }
        let mut req = AppendRequest::new(draft);
        req.salts = Some(payload.recorded_salts());
        req.blobs = blobs;
        let hash = journal.append(req).unwrap();
        hashes.insert(header.hash.0, hash);
    }
}

/// AC-13, other way round: what the first entries say has to be what the project holds, also if every
/// digest fits.
#[test]
fn a_project_that_is_not_what_its_first_entries_say_is_no_match() {
    let base = lab("replay-life-forged");
    run(&mut session(&base, None), "project.create_project@1", &[("target", s("root:work/p")), ("label", s("A"))]);
    {
        let mut t = session(&base, Some(("p", OpenMode::Write)));
        // Something that a replay carries out, so that an honest journal is a match.
        cloud(&mut t, "ring", 0.0);
        run(&mut t, "project.save_project_as@1", &[("target", s("root:work/q")), ("label", s("B"))]);
    }
    let put = |to: &Path, bytes: &[u8]| {
        let blobs = fid_store::cas::BlobStore::open(&to.join("blobs")).unwrap();
        fid_canon::Digest(blobs.put_bytes(bytes, Default::default()).unwrap().digest().to_bytes())
    };
    let other = Uuid::parse("017f22e2-79b0-7cc3-98c4-dc0c0c07398f").unwrap();
    // Which project, the text for a message, what the command says, and what the report has to say.
    type Forge<'a> = Box<dyn Fn(&mut EntryDraft, &mut Vec<fid_canon::Digest>, fid_canon::Digest, &Path) + 'a>;
    let command = |d: &mut EntryDraft, run: &dyn Fn(&mut CommandDraft)| {
        if let DraftBody::Command(c) = &mut d.body {
            run(c);
        }
    };
    /// The project, the namespace and the head that the last record of a copy names.
    fn copied(c: &CommandDraft) -> Option<(Uuid, Uuid, Uuid)> {
        let body = c.events.first().filter(|e| at(e, &["type"]) == "ProjectCopiedFrom")?;
        let id = |path: &[&str]| Uuid::parse(&at(body, path)).unwrap();
        Some((id(&["body", "project"]), id(&["body", "namespace"]), id(&["body", "source", "project"])))
    }
    let event = |c: &mut CommandDraft, blobs: &mut Vec<fid_canon::Digest>, body: CValue, record: Vec<u8>, to: &Path| {
        let CValue::Obj(e) = &mut c.events[0] else { panic!() };
        e.insert("body".to_string(), body);
        let digest = put(to, &record);
        c.outputs = vec![OutputDigest { entity: c.outputs[0].entity.clone(), digest }];
        *blobs = vec![digest];
    };
    let copy_of = |source: Option<Uuid>, wrong_head: bool| -> Forge<'_> {
        Box::new(move |d, blobs, _, to| {
            // The head it was copied at is that of its session header.
            let journal = all_headers(to);
            let head = journal.last().map(|h| at(h, &["prev"]));
            command(d, &|c| {
                let Some((project, namespace, from)) = copied(c) else { return };
                let head = head.as_deref().filter(|_| !wrong_head).and_then(fid_journal::parse_digest);
                let head = head.unwrap_or(fid_canon::Digest([7; 32]));
                let from = SourceRef { project: source.unwrap_or(from), head };
                let record = IdentityRecord::copy(project, namespace, from).unwrap();
                let mut now = blobs_of(c);
                event(c, &mut now, record.to_value(), record.to_bytes(), to);
            });
            if let DraftBody::Command(c) = &d.body {
                if c.id.starts_with("project.") {
                    *blobs = blobs_of(c);
                }
            }
        })
    };
    fn blobs_of(c: &CommandDraft) -> Vec<fid_canon::Digest> {
        c.outputs.iter().map(|o| o.digest).collect()
    }
    let cases: Vec<(&str, &str, Forge<'_>, &str, &str)> = vec![
        ("q", "an honest one", copy_of(None, false), "", "IDENTICAL"),
        ("p", "an honest source", Box::new(|_, _, _, _| {}), "", "IDENTICAL"),
        ("q", "another source", copy_of(Some(other), false), "source_mismatch", "NOT_REPLAYABLE"),
        ("q", "another head of the source", copy_of(None, true), "source_mismatch", "NOT_REPLAYABLE"),
        (
            "p",
            "a copy that is not of this project",
            Box::new(|d, blobs, prev, to| {
                command(d, &|c| {
                    if at(&c.events[0], &["type"]) == "ProjectSavedAs" {
                        let copy = Uuid::parse(&at(&c.events[0], &["body", "copy"])).unwrap();
                        let record = SavedAsRecord::new(other, copy, prev).unwrap();
                        c.outputs[0].entity = Some(other.to_string());
                        let mut now = blobs_of(c);
                        event(c, &mut now, record.to_value(), record.to_bytes(), to);
                    }
                });
                if let DraftBody::Command(c) = &d.body {
                    if c.id.starts_with("project.") {
                        *blobs = blobs_of(c);
                    }
                }
            }),
            "wrong_project",
            "NOT_REPLAYABLE",
        ),
        (
            "p",
            "a seed that the command does not write",
            Box::new(|d, _, _, _| command(d, &|c| c.seed = 5)),
            "the entry differs in: command",
            "DIVERGENT",
        ),
        (
            "p",
            "another class",
            Box::new(|d, _, _, _| command(d, &|c| c.class = SideEffect::W2)),
            "bad_shape",
            "NOT_REPLAYABLE",
        ),
    ];
    // What the commands refuse. The journal is sound, so only the look at the entry finds it.
    let args = |key: &'static str, value: &'static str| -> Forge<'_> {
        Box::new(move |d, _, _, _| {
            command(d, &|c| {
                if let (true, CValue::Obj(args)) = (c.id.starts_with("project."), &mut c.args) {
                    args.insert(key.to_string(), s(value));
                }
            });
        })
    };
    let mut cases = cases;
    for (key, value, says) in [
        ("target", "/home/jane.doe/acme/p", "whole path"),
        ("target", "file:p", "nobody but a person"),
        ("target", "", "the target is empty"),
        ("target", "root:../../x", "no handle"),
        ("target", "root:work/", "no handle"),
        ("label", "", "refuses the label"),
        ("label", "a\u{0}\n\u{202e}b", "refuses the label"),
    ] {
        cases.push(("p", value, args(key, value), says, "NOT_REPLAYABLE"));
    }
    cases.push((
        "p",
        "a save-as of an agent",
        Box::new(|d, _, _, _| {
            if matches!(&d.body, DraftBody::Command(c) if c.id == "project.save_project_as") {
                d.principal.kind = fid_types::PrincipalKind::Agent;
            }
        }),
        "agent principal",
        "NOT_REPLAYABLE",
    ));
    for (i, (project, what, change, says, outcome)) in cases.into_iter().enumerate() {
        let place = base.join(format!("forged-{i}"));
        std::fs::create_dir(&place).unwrap();
        let to = place.join("p");
        write_anew(&base.join(project), &to, |d, blobs, prev| {
            if let DraftBody::Command(c) = &mut d.body {
                // The entry of a save-as says at which head it was made, which is another one here.
                if at(&c.events[0], &["type"]) == "ProjectSavedAs" {
                    let id = |k: &str| Uuid::parse(&at(&c.events[0], &["body", k])).unwrap();
                    let record = SavedAsRecord::new(id("project"), id("copy"), prev).unwrap();
                    let CValue::Obj(e) = &mut c.events[0] else { panic!() };
                    e.insert("body".to_string(), record.to_value());
                    c.outputs[0].digest = put(&to, &record.to_bytes());
                    *blobs = blobs_of(c);
                }
            }
            change(d, blobs, prev, &to);
        });
        // The program refuses to open most of them. The process that verifies opens no session.
        let report = worker(&to, &place.join("fid-replay-0"), &[]).unwrap();
        assert_eq!(at(&report, &["aggregate"]), outcome, "{what}: {report:?}");
        let state = if says.contains('_') { "damaged" } else { "sound" };
        assert_eq!(at(&report, &["journal", "state"]), state, "{what}: {report:?}");
        if outcome == "DIVERGENT" {
            // After damage nobody can say that it is one.
            let store = Store::open(&to, OpenMode::Read).unwrap();
            let sql = "SELECT b.digest FROM entry_blobs b JOIN entries e ON e.hash = b.entry_hash \
                       WHERE b.role = 'payload' AND e.seq = 1";
            let digest: String = store.read(|c| c.query_row(sql, [], |r| r.get(0))).unwrap();
            std::fs::remove_file(store.blobs().path_of(&fid_types::Digest::parse(&digest).unwrap())).unwrap();
            drop(store);
            let report = worker(&to, &place.join("fid-replay-1"), &[]).unwrap();
            assert_eq!(at(&report, &["aggregate"]), "NOT_REPLAYABLE", "{report:?}");
            assert_eq!(at(&report, &["counts", "divergent"]), "0", "{report:?}");
        }
        if says.is_empty() {
            assert_eq!(list(&report, "checked").len(), 2, "{what}: {report:?}");
            assert_eq!(list(&report, "entries").len(), 1, "{what}: {report:?}");
        } else {
            assert!(format!("{report:?}").contains(says), "{what}: {report:?}");
        }
    }
    std::fs::remove_dir_all(&base).unwrap();
}

/// D-110, 7: an entry of an older program with a whole path is counted when the project is copied, and
/// the answer does not hold the path.
#[test]
fn a_copy_says_how_many_entries_hold_whole_paths() {
    let base = lab("replay-life-paths");
    projects(&base);
    let old = base.join("old");
    std::fs::create_dir(&old).unwrap();
    write_anew(&base.join("p"), &old.join("p"), |d, blobs, prev| {
        let DraftBody::Command(c) = &mut d.body else { return };
        let CValue::Obj(args) = &mut c.args else { panic!() };
        match c.id.as_str() {
            "project.create_project" => drop(args.insert("target".to_string(), s("/home/jane.doe/acme/p"))),
            // The path of an import was in its event too. No label is a path.
            "import.mesh_3mf" => drop(args.insert("source".to_string(), s("C:\\jane.doe\\part.3mf"))),
            "geo.create_point_set" => drop(args.insert("name".to_string(), s("a/b"))),
            "project.save_project_as" => {
                let id = |k: &str| Uuid::parse(&at(&c.events[0], &["body", k])).unwrap();
                let record = SavedAsRecord::new(id("project"), id("copy"), prev).unwrap();
                let CValue::Obj(e) = &mut c.events[0] else { panic!() };
                e.insert("body".to_string(), record.to_value());
                let to = fid_store::cas::BlobStore::open(&old.join("p/blobs")).unwrap();
                let digest = to.put_bytes(&record.to_bytes(), Default::default()).unwrap().digest();
                c.outputs[0].digest = fid_canon::Digest(digest.to_bytes());
                *blobs = vec![c.outputs[0].digest];
            }
            _ => {}
        }
    });
    std::fs::create_dir(old.join("in")).unwrap();
    for (place, count, first) in [(&base, "0", vec![]), (&old, "2", vec![s("2"), s("4")])] {
        let mut t = session(place, Some(("p", OpenMode::Write)));
        let saved = run(&mut t, "project.save_project_as@1", &[("target", s("root:work/r"))]);
        assert_eq!(at(&saved, &["whole_paths", "count"]), count, "{saved:?}");
        let CValue::Obj(all) = &saved else { panic!() };
        let CValue::Obj(paths) = &all["whole_paths"] else { panic!("{saved:?}") };
        assert_eq!(paths["complete"], CValue::Bool(true), "{saved:?}");
        assert_eq!(paths["first"], CValue::Arr(first));
        assert!(!format!("{saved:?}").contains("jane.doe"));
    }
    std::fs::remove_dir_all(&base).unwrap();
}

/// AC-13: another label in the store, with a row that names the changed payload.
#[test]
fn a_changed_label_is_no_match() {
    let base = lab("replay-life-label");
    projects(&base);
    assert_eq!(at(&replay(&base, "p", &[]), &["aggregate"]), "IDENTICAL");
    let dir = base.join("p");
    let digest: String = {
        let store = Store::open(&dir, OpenMode::Read).unwrap();
        let sql = "SELECT b.digest FROM entry_blobs b JOIN entries e ON e.hash = b.entry_hash \
                   WHERE b.role = 'payload' AND e.seq = 2";
        store.read(|c| c.query_row(sql, [], |r| r.get(0))).unwrap()
    };
    let (location, lock) = ProjectLocation::open(&dir, OpenMode::Write).unwrap();
    let blobs = fid_store::cas::BlobStore::open(&dir.join("blobs")).unwrap();
    let path = blobs.path_of(&fid_types::Digest::parse(&digest).unwrap());
    let CValue::Obj(mut payload) = parse_with_limits(&std::fs::read(path).unwrap(), 1 << 20, MAX_DEPTH).unwrap() else {
        panic!()
    };
    let Some(CValue::Obj(args)) = payload.get_mut("args") else { panic!() };
    assert_eq!(args.insert("label".to_string(), s("Casing")), Some(s("Housing")));
    let new = blobs.put_bytes(&to_canonical_bytes(&CValue::Obj(payload)).unwrap(), Default::default()).unwrap();
    let db = fid_store::schema::open_write(&location, &lock.unwrap()).unwrap();
    let sql = "SELECT sql FROM sqlite_master WHERE name = 'entry_blobs_no_update'";
    let trigger: String = db.connection().query_row(sql, [], |r| r.get(0)).unwrap();
    db.connection().execute_batch("DROP TRIGGER entry_blobs_no_update").unwrap();
    let sql = format!("UPDATE entry_blobs SET digest = '{}' WHERE digest = '{digest}'", new.digest());
    assert_eq!(db.connection().execute(&sql, []).unwrap(), 1);
    // A database without it would not be opened at all.
    db.connection().execute_batch(&trigger).unwrap();
    drop(db);
    // The program refuses to open it, so the process that verifies looks at it.
    let report = worker(&dir, &base.join("fid-replay-0"), &[]).unwrap();
    assert_eq!(at(&report, &["aggregate"]), "NOT_REPLAYABLE", "{report:?}");
    assert_eq!(at(&report, &["journal", "seq"]), "2");
    assert_eq!(at(&report, &["counts", "divergent"]), "0");
    let words = format!("{:?}", list(&report, "does_not_show"));
    assert!(words.contains("The check of the journal stopped at the damage"), "{words}");
    std::fs::remove_dir_all(&base).unwrap();
}

/// What [`append_as`] writes.
#[derive(Clone, Copy, PartialEq)]
enum As {
    /// The header as it is, but for its place.
    Same,
    /// Of a version that does not exist yet, with a member that nobody knows here.
    Newer,
    /// The same, and with an event in its payload that nobody knows here.
    NewerEvent,
    /// With another version, but the `hash` of before: damage.
    VersionChanged,
}

/// Appends an entry with `header` and the payload of the entry that the header is from.
fn append_as(dir: &Path, header: &CValue, how: As, branch: &str, seq: usize, prev: &str) -> String {
    let store = Store::open(dir, OpenMode::Write).unwrap();
    let sql = "SELECT digest FROM entry_blobs WHERE role = 'payload' AND entry_hash = ?1";
    let of = at(header, &["hash"]);
    let mut payload: String = store.read(|c| c.query_row(sql, [&of], |r| r.get(0))).unwrap();
    if how == As::NewerEvent {
        let bytes = store.blobs().read_object(&fid_types::Digest::parse(&payload).unwrap(), 1 << 20).unwrap();
        let CValue::Obj(mut o) = parse_with_limits(&bytes, 1 << 20, MAX_DEPTH).unwrap() else { panic!() };
        assert!(o.insert("events".to_string(), CValue::Arr(vec![obj(&[("something", s("new"))])])).is_some());
        let new = store.blobs().put_bytes(&to_canonical_bytes(&CValue::Obj(o)).unwrap(), Default::default()).unwrap();
        payload = new.digest().to_string();
    }
    let mut header = header.clone();
    let CValue::Obj(o) = &mut header else { panic!() };
    o.remove("hash").unwrap();
    if matches!(how, As::Newer | As::NewerEvent) {
        o.insert("schema_version".to_string(), CValue::Num(7.0));
        o.insert("new".to_string(), s("x"));
    }
    o.insert("prev".to_string(), s(prev));
    o.insert("seq".to_string(), s(&seq.to_string()));
    o.insert("branch".to_string(), s(branch));
    let hash = fid_canon::digest_bytes(&to_canonical_bytes(&header).unwrap()).to_string();
    let kind = at(&header, &["kind"]);
    let CValue::Obj(o) = &mut header else { panic!() };
    if how == As::VersionChanged {
        o.insert("schema_version".to_string(), CValue::Num(7.0));
    }
    o.insert("hash".to_string(), s(&hash));
    let mut txn = store.transaction();
    let text = |t: &str| fid_store::Value::Text(t.to_string());
    let bytes = to_canonical_bytes(&header).unwrap();
    txn.insert(
        "entries",
        &[
            ("seq", fid_store::Value::Integer(seq as i64)),
            ("hash", text(&hash)),
            ("stream", text("record")),
            ("branch", text(branch)),
            ("kind", text(&kind)),
            ("prev_hash", text(prev)),
            ("header", fid_store::Value::Blob(bytes)),
        ],
    );
    txn.insert("entry_blobs", &[("entry_hash", text(&hash)), ("digest", text(&payload)), ("role", text("payload"))]);
    // As every append does.
    txn.upsert("heads", &[("branch", text(branch))], &[("entry_hash", text(&hash))]);
    txn.commit().unwrap();
    hash
}

const NEWER: &str = "this was written by a newer version of the program";

/// A project of two entries, in the folder `p`, and the headers of both.
fn two_entries(base: &Path) -> (std::path::PathBuf, Vec<CValue>) {
    run(&mut session(base, None), "project.create_project@1", &[("target", s("root:work/p")), ("label", s("A"))]);
    let dir = base.join("p");
    let headers = all_headers(&dir);
    (dir, headers)
}

/// What each way to open the project in `base` says, none of which succeeds or changes it.
fn refusals(base: &Path) -> Vec<String> {
    let database = || std::fs::read(base.join("p/project.db")).unwrap();
    let before = database();
    let mut out = Vec::new();
    for mode in [OpenMode::Write, OpenMode::Read] {
        let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
        out.push(h.open_project(ProjectRef::Handle("root:work/p".into()), mode).map(|_| ()).unwrap_err().to_string());
    }
    let opened = send(&mut session(base, None), "project.open_project@1", obj(&[("source", s("root:work/p"))]));
    out.push(opened.error.as_ref().unwrap().message.clone());
    assert!(database() == before);
    out
}

/// CORE.JRN.ENTRY REQ-022, AC-15: a project that a newer program wrote is no damaged one. Whoever opens it is
/// told what to do, and nothing in it changes. That holds for an entry without a change and for a command whose
/// event nobody knows here, which fails before its header is looked at. RPL.EXEC.REPORT AC-15: a replay says so.
#[test]
fn a_project_of_a_newer_program_says_so() {
    for (name, which, how) in [("header", 0, As::Newer), ("command", 1, As::NewerEvent)] {
        let base = lab(&format!("replay-life-newer-{name}"));
        let (dir, headers) = two_entries(&base);
        // The entry of a newer program is the last one, and then an older one follows it.
        let newer = append_as(&dir, &headers[which], how, "main", 3, &at(&headers[1], &["hash"]));
        for more in [false, true] {
            if more {
                append_as(&dir, &headers[0], As::Same, "main", 4, &newer);
            }
            for said in refusals(&base) {
                assert!(said.contains(NEWER), "{name} {more}: {said}");
                assert!(said.contains("update the program to open it"), "{name} {more}: {said}");
                for word in ["schema", "chain", "damaged", "invariant", "payload"] {
                    assert!(!said.contains(word), "{name} {more}: {word}: {said}");
                }
            }
            let report = worker(&dir, &base.join(format!("fid-replay-{more}")), &[]).unwrap();
            says_newer(&report);
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
}

/// The report of a replay of a project in which a newer program wrote (RPL.EXEC.REPORT REQ-022).
fn says_newer(report: &CValue) {
    assert_eq!(at(report, &["aggregate"]), "NOT_REPLAYABLE", "{report:?}");
    assert_eq!(at(report, &["counts", "identical"]), "0", "{report:?}");
    assert_eq!(at(report, &["counts", "checked"]), "0", "{report:?}");
    assert_eq!(at(report, &["journal", "state"]), "not_checked", "{report:?}");
    assert!(at(report, &["journal", "reason"]).starts_with(NEWER), "{report:?}");
    let all = format!("{report:?}");
    for word in ["damage", "corrupt", "does not fit"] {
        assert!(!all.contains(word), "{word}: {all}");
    }
}

/// JRN.CHAIN.VERIFY REQ-011, REQ-012: an entry of a newer program hides no damage before it, and nobody
/// is told that a newer program would help.
#[test]
fn a_newer_entry_hides_no_damage() {
    let base = lab("replay-life-newer-damage");
    let (dir, headers) = two_entries(&base);
    let last = append_as(&dir, &headers[0], As::Same, "main", 3, &at(&headers[1], &["hash"]));
    append_as(&dir, &headers[1], As::NewerEvent, "main", 4, &last);
    // The database refuses such a change of an entry, and whoever does it all the same goes round that.
    let (location, lock) = fid_store::ProjectLocation::open(&dir, OpenMode::Write).unwrap();
    let db = fid_store::schema::open_write(&location, &lock.unwrap()).unwrap();
    let trigger = "SELECT name, sql FROM sqlite_master WHERE type = 'trigger' AND tbl_name = 'entries'";
    let triggers: Vec<(String, String)> = db
        .connection()
        .prepare(trigger)
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for (name, _) in &triggers {
        db.connection().execute_batch(&format!("DROP TRIGGER {name}")).unwrap();
    }
    db.connection().execute_batch("UPDATE entries SET header = CAST('{}' AS BLOB) WHERE seq = 1").unwrap();
    for (_, sql) in &triggers {
        db.connection().execute_batch(sql).unwrap();
    }
    drop(db);
    for said in refusals(&base) {
        assert!(said.contains("sequence 1") || said.contains("entry 1"), "{said}");
        assert!(!said.contains("update the program"), "that would not help: {said}");
    }
    let report = worker(&dir, &base.join("fid-replay-0"), &[]).unwrap();
    assert_eq!(at(&report, &["journal", "state"]), "damaged", "{report:?}");
    assert_eq!(at(&report, &["journal", "seq"]), "1", "{report:?}");
    std::fs::remove_dir_all(&base).unwrap();
}

/// JRN.CHAIN.VERIFY REQ-012: everybody can compute a hash, so an entry with a higher version and its own hash
/// is damage where the entry before or after it does not fit.
#[test]
fn a_forged_version_is_damage() {
    for before in [true, false] {
        let base = lab(&format!("replay-life-forged-{before}"));
        let (dir, headers) = two_entries(&base);
        let hash = |h: &CValue| at(h, &["hash"]);
        if before {
            append_as(&dir, &headers[0], As::Newer, "main", 3, &hash(&headers[0]));
        } else {
            append_as(&dir, &headers[0], As::Newer, "main", 3, &hash(&headers[1]));
            append_as(&dir, &headers[0], As::Same, "main", 4, &hash(&headers[1]));
        }
        let mut said = refusals(&base);
        assert!(said.iter().all(|s| s.contains("sequence 3") || s.contains("entry 3")), "{said:?}");
        assert!(!format!("{said:?}").contains("update the program"), "{said:?}");
        let report = worker(&dir, &base.join("fid-replay-0"), &[]).unwrap();
        assert_eq!(at(&report, &["journal", "state"]), "damaged", "{report:?}");
        assert_eq!(at(&report, &["journal", "seq"]), "3", "{report:?}");
        said.push(at(&report, &["journal", "reason"]));
        assert!(said.last().unwrap().contains("broken"), "{said:?}");
        std::fs::remove_dir_all(&base).unwrap();
    }
}

/// CORE.JRN.ENTRY REQ-022: a changed version number is damage and not a newer program.
#[test]
fn a_changed_version_number_is_damage() {
    let base = lab("replay-life-version");
    let (dir, headers) = two_entries(&base);
    append_as(&dir, &headers[0], As::VersionChanged, "main", 3, &at(&headers[1], &["hash"]));
    let mut said = refusals(&base);
    let report = worker(&dir, &base.join("fid-replay-0"), &[]).unwrap();
    assert_eq!(at(&report, &["journal", "state"]), "damaged", "{report:?}");
    assert_eq!(at(&report, &["journal", "seq"]), "3", "{report:?}");
    said.push(format!("{report:?}"));
    for said in said {
        assert!(!said.contains("newer version"), "{said}");
    }
    std::fs::remove_dir_all(&base).unwrap();
}

/// JRN.CHAIN.VERIFY AC-8: the same with the version changed and the old hash is damage.
#[test]
fn a_changed_version_on_another_branch_is_damage() {
    let base = lab("replay-life-version-branch");
    let (dir, headers) = two_entries(&base);
    let mut t = session(&base, Some(("p", OpenMode::Read)));
    append_as(&dir, &headers[0], As::VersionChanged, "agent/b", 3, &at(&headers[1], &["hash"]));
    let checked = send(&mut t, "journal.verify_chain@1", obj(&[])).result.unwrap();
    assert_eq!(at(&checked, &["failure", "reason"]), "hash_mismatch", "{checked:?}");
    assert!(!format!("{checked:?}").contains("newer version"), "{checked:?}");
    let e = format!("{:?}", send(&mut t, "journal.list_entries@1", obj(&[])).error.unwrap());
    assert!(e.contains("invariant_violated") && e.contains("corrupt"), "{e}");
    assert!(!e.contains("newer version"), "{e}");
    let report = format!("{:?}", send(&mut t, "journal.replay_exact@1", obj(&[])).result.unwrap());
    assert!(report.contains("hash_mismatch") && !report.contains("newer version"), "{report}");
    std::fs::remove_dir_all(&base).unwrap();
}

/// JRN.CHAIN.VERIFY REQ-011: a newer program can write while a project is open for reading, here on another
/// branch. What checks, lists or replays it then says what it is, and so does opening it.
#[test]
fn a_newer_entry_on_another_branch_is_named_too() {
    let base = lab("replay-life-newer-branch");
    let (dir, headers) = two_entries(&base);
    let mut t = session(&base, Some(("p", OpenMode::Read)));
    append_as(&dir, &headers[0], As::Newer, "agent/b", 3, &at(&headers[1], &["hash"]));
    for said in refusals(&base) {
        assert!(said.contains(NEWER), "{said}");
    }
    let checked = send(&mut t, "journal.verify_chain@1", obj(&[])).result.unwrap();
    assert_eq!(at(&checked, &["failure", "reason"]), "unknown_version", "{checked:?}");
    assert!(at(&checked, &["failure", "note"]).starts_with(NEWER), "{checked:?}");
    for command in ["journal.list_entries@1", "journal.replay_exact@1"] {
        let done = send(&mut t, command, obj(&[]));
        if command == "journal.replay_exact@1" {
            says_newer(&done.result.unwrap());
            continue;
        }
        let e = done.error.unwrap();
        let says = format!("{e:?}");
        assert!(says.to_lowercase().contains("precondition") && !says.contains("invariant"), "{says}");
        assert!(e.message.contains(NEWER) && !e.message.contains("corrupt"), "{e:?}");
    }
    std::fs::remove_dir_all(&base).unwrap();
}

/// D-077: the session header names the profile that the host gives, every header without one is as before,
/// and the report of a replay compares.
#[test]
fn a_session_names_the_profile_in_force() {
    let base = lab("replay-life-profile");
    run(&mut session(&base, None), "project.create_project@1", &[("target", s("root:work/p")), ("label", s("A"))]);
    let digest = |name: &str| fid_canon::digest_bytes(name.as_bytes());
    let open = |profile: Option<&str>| {
        let mut comp = Composition::workspace().unwrap();
        if let Some(profile) = profile {
            comp = comp.with_profile_digest(digest(profile));
        }
        let roots = roots("work", "export", &base);
        let mut h = InProcessHost::with_host(plain_host(), PortKind::Cli, roots, comp).unwrap();
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        tracker(h.into_transport())
    };
    let report = |profile: Option<&str>| {
        let done = send(&mut open(profile), "journal.replay_exact@1", obj(&[]));
        assert_eq!(done.outcome, Outcome::Computed, "{done:?}");
        let report = done.result.unwrap();
        assert_eq!(at(&report, &["aggregate"]), "IDENTICAL", "{report:?}");
        let CValue::Obj(o) = &report else { panic!() };
        o["profile"].clone()
    };
    cloud(&mut open(None), "a", 0.0);
    assert_eq!(report(None), obj(&[("recorded", CValue::Arr(vec![]))]), "nothing recorded and nothing claimed");
    cloud(&mut open(Some("lean")), "b", 0.1);
    let headers: Vec<_> =
        all_headers(&base.join("p")).into_iter().filter(|h| at(h, &["kind"]) == "session_header").collect();
    let profiles: Vec<_> = headers.iter().map(|h| text_at(h, &["session", "profile_digest"])).collect();
    assert_eq!(profiles, [None, None, Some(digest("lean").to_string())]);
    let lean = s(&digest("lean").to_string());
    let recorded = ("recorded", CValue::Arr(vec![lean.clone()]));
    assert_eq!(report(None), obj(std::slice::from_ref(&recorded)));
    assert_eq!(report(Some("lean")), obj(&[recorded.clone(), ("used", lean)]));
    let other = report(Some("regulated"));
    assert_eq!(at(&other, &["used"]), digest("regulated").to_string());
    assert_eq!(at(&other, &["note"]), fid_journal::replay::OTHER_PROFILE);

    // A part of the journal: the header that names the profile of its entries lies before it.
    let last = all_headers(&base.join("p")).len().to_string();
    let part = |from: &str, to: &str| {
        let span = obj(&[("from_seq", s(from)), ("to_seq", s(to))]);
        let done = send(&mut open(None), "journal.replay_exact@1", span);
        let CValue::Obj(o) = done.result.unwrap() else { panic!() };
        o["profile"].clone()
    };
    assert_eq!(at(headers.last().unwrap(), &["seq"]).parse::<usize>().unwrap() + 1, last.parse::<usize>().unwrap());
    assert_eq!(part(&last, &last), obj(&[recorded]));
    assert_eq!(part("1", at(&headers[1], &["seq"]).as_str()), obj(&[("recorded", CValue::Arr(vec![]))]));
    std::fs::remove_dir_all(&base).unwrap();
}

/// CORE.JRN.ENTRY REQ-020: the sessions that make a project and a copy of it name the profile too.
#[test]
fn new_projects_and_copies_name_the_profile() {
    let base = lab("replay-life-profile-made");
    let lean = fid_canon::digest_bytes(b"lean");
    let open = |project: Option<&str>| {
        let comp = Composition::workspace().unwrap().with_profile_digest(lean);
        let mut h =
            InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", &base), comp).unwrap();
        if let Some(p) = project {
            h.open_project(ProjectRef::Handle(format!("root:work/{p}")), OpenMode::Write).unwrap();
        }
        tracker(h.into_transport())
    };
    run(&mut open(None), "project.create_project@1", &[("target", s("root:work/p")), ("label", s("A"))]);
    run(&mut open(Some("p")), "project.save_project_as@1", &[("target", s("root:work/q"))]);
    for dir in [base.join("p"), base.join("q")] {
        let sessions: Vec<_> = all_headers(&dir).into_iter().filter(|h| at(h, &["kind"]) == "session_header").collect();
        assert!(!sessions.is_empty());
        for h in sessions {
            assert_eq!(text_at(&h, &["session", "profile_digest"]), Some(lean.to_string()), "{dir:?}");
        }
    }
    std::fs::remove_dir_all(&base).unwrap();
}

const RECORDS: &str = "the record of a check, whose version `fid-compose/src/gdt/mod.rs` takes from the replay";

/// The files that use the version of their crate, which rises with a release, and why that is in no entry and in
/// no digest that is compared later. An audited command takes it from `observe::program_version`, which a replay
/// answers with the recorded one; the version of a calculation is a constant of its own.
const USES_THE_VERSION: &[(&str, &str)] = &[
    ("fid-app-manifest/src/export.rs", "a tool of the build"),
    ("fid-compose/src/bin/fid.rs", "what `fid --version` says"),
    ("fid-compose/src/capture/report.rs", "`observe::program_version`"),
    ("fid-compose/src/compose.rs", "what `observe::program_version` starts from"),
    ("fid-compose/src/doctor.rs", "the check of an installation"),
    ("fid-compose/src/gdt/mod.rs", "`observe::program_version`, and the same for what the records of `fid-gdt` name"),
    ("fid-compose/src/ledger.rs", "a status that is asked for and not committed"),
    ("fid-compose/src/quality.rs", "`accept.evaluate_gate` commits nothing"),
    ("fid-compose/src/unreleased.rs", "a check that leaves the version of the program open"),
    ("fid-desktop/src/a11y.rs", "the window"),
    ("fid-desktop/src/main.rs", "what `fid-desktop --version` says"),
    ("fid-project-cmd/src/lifecycle.rs", "the session header, which says who wrote"),
    ("fid-eval-board/src/main.rs", "a tool"),
    ("fid-eval-harness/src/main.rs", "a tool"),
    ("fid-eval-harness/src/run/mod.rs", "a tool"),
    ("fid-eval-redteam/src/main.rs", "a tool"),
    ("fid-eval-suite/src/main.rs", "a tool"),
    ("fid-gdt/src/dim/angle/mod.rs", RECORDS),
    ("fid-gdt/src/dim/linear/mod.rs", RECORDS),
    ("fid-gdt/src/dim/ptdev/mod.rs", RECORDS),
    ("fid-gdt/src/dim/radial/mod.rs", RECORDS),
    ("fid-gdt/src/dim/scalar/mod.rs", RECORDS),
    ("fid-gdt/src/form/mod.rs", RECORDS),
    ("fid-gdt/src/loc/mod.rs", RECORDS),
    ("fid-knp1-lint/src/cli.rs", "a tool"),
    ("fid-mcp/src/session/mod.rs", "what a server says of itself"),
    ("fid-net/src/https.rs", "what a request says of itself"),
    ("fid-qif-gen/src/emit_rust.rs", "a tool of the build"),
    ("fid-rdl-gen/src/ls/mod.rs", "a tool"),
    ("fid-report/src/balloon/entry/command.rs", "no command of `fid` commits it"),
    ("fid-scan-cpt/src/eval.rs", "no command of `fid` commits it"),
    ("fid-shell/src/a11y/tree.rs", "the window"),
    ("fid-slice/src/lib.rs", "a program of its own"),
    ("fid-stats-cmd/src/analysis.rs", "no command of `fid` commits it"),
    ("fid-stats-cmd/src/chart.rs", "no command of `fid` commits it"),
    ("fid-stats-cmd/src/compare.rs", "no command of `fid` commits it"),
    ("fid-stats-cmd/src/control.rs", "no command of `fid` commits it"),
    ("fid-stats/src/control.rs", "no command of `fid` commits it"),
    ("fid-verify/src/report.rs", "what the verifier says of itself"),
];

/// REQ-023: a version in a digest makes every project unreadable, or every replay a difference, for the next
/// release. Whoever uses it in another file says here why it does not.
#[test]
fn the_version_of_the_program_is_in_no_new_place() {
    fn look(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
            if entry.is_dir() {
                look(&entry, found);
            } else if entry.extension().is_some_and(|e| e == "rs")
                && std::fs::read_to_string(&entry).unwrap().contains("env!(\"CARGO_PKG_VERSION\")")
            {
                found.push(entry);
            }
        }
    }
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = Vec::new();
    for entry in std::fs::read_dir(&crates).unwrap().map(|e| e.unwrap().path().join("src")).filter(|p| p.is_dir()) {
        look(&entry, &mut found);
    }
    let name = |p: &PathBuf| p.strip_prefix(&crates).unwrap().to_str().unwrap().replace('\\', "/");
    let found: std::collections::BTreeSet<String> = found.iter().map(name).collect();
    // The command line and the tools of the repository say it to people only.
    let found: std::collections::BTreeSet<_> = found
        .iter()
        .map(String::as_str)
        .filter(|f| !f.starts_with("fid-cli/") && !f.starts_with("fid-xtask/"))
        .collect();
    assert_eq!(found, USES_THE_VERSION.iter().map(|(file, _)| *file).collect());
}

/// RPL.EXEC.REPORT REQ-023, AC-17: a report names the version of the program that made it. Another version that
/// replays it says that it is another, and finds no difference in that.
#[test]
fn a_text_that_names_the_version_is_no_difference() {
    let base = lab("replay-life-version-of-the-program");
    let ask = obj(&[("target", s("root:work/p")), ("label", s("A"))]);
    let made = send(&mut session(&base, None), "project.create_project@1", ask).result.unwrap();
    let project = text_at(&made, &["project"]).unwrap_or_else(|| panic!("{made:?}"));
    let open = |version: Option<&str>| {
        let mut comp = Composition::workspace().unwrap();
        if let Some(version) = version {
            comp = comp.with_program_version(version);
        }
        let mut h =
            InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", &base), comp).unwrap();
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        tracker(h.into_transport())
    };
    let older = "0.0.0-older";
    let export = |t: &mut Track, name: &str| {
        let made = send(t, "report.create_report@1", obj(&[("title", s(name)), ("project", s(&project))]));
        let resolved = text_at(&made.result.unwrap(), &["report_id"]).unwrap();
        run(t, "report.export_pdf@1", &[("name", s(name)), ("resolved", s(&resolved)), ("root", s("root:work"))]);
        std::fs::read(base.join(name)).unwrap()
    };
    let mut t = open(Some(older));
    let ring = cloud(&mut t, "a", 0.0);
    let fitted = [("element", s(&ring)), ("name", s("plane"))];
    let plane = at(&run(&mut t, "fit.ls_plane@1", &fitted), &["element"]);
    let step = [
        ("elements", CValue::Arr(vec![s(&plane)])),
        ("target", s("root:work/plane.step")),
        ("unit", s("mm")),
        ("frame", s("world")),
    ];
    run(&mut t, "export.cad_step@1", &step);
    let written = String::from_utf8(std::fs::read(base.join("plane.step")).unwrap()).unwrap();
    assert_eq!(written.matches(&format!("fid {older}")).count(), 2, "{written}");
    let first = export(&mut t, "older.pdf");
    drop(t);
    let now = env!("CARGO_PKG_VERSION");
    let member = |version: Option<&str>| {
        let done = send(&mut open(version), "journal.replay_exact@1", obj(&[]));
        let report = done.result.unwrap();
        assert_eq!(at(&report, &["aggregate"]), "IDENTICAL", "{report:?}");
        let CValue::Obj(o) = &report else { panic!() };
        o["program"].clone()
    };
    let recorded = CValue::Arr(vec![s(older), s(now)]);
    let other = member(None);
    assert_eq!(at(&other, &["note"]), fid_journal::replay::OTHER_PROGRAM);
    assert_eq!(at(&other, &["used"]), now);
    // The project was made by this version.
    let CValue::Obj(o) = &other else { panic!() };
    assert_eq!(o["recorded"], recorded);
    assert_eq!(at(&member(Some(older)), &["used"]), older);
    // The version does stand in the file: the same report by this one is another file.
    assert_ne!(first, export(&mut open(None), "now.pdf"));
    assert_eq!(at(&member(None), &["used"]), now);
    let report = worker(&base.join("p"), &base.join("fid-replay-version"), &[]).unwrap();
    assert_eq!(at(&report, &["aggregate"]), "IDENTICAL", "{report:?}");
    std::fs::remove_dir_all(&base).unwrap();
}
