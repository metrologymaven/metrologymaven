//! AC-15 of spec node AUTO.SURF.COMPOSE: the two reads of the whole journal over a real project.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::ProjectRef;
use fid_store::{OpenMode, Store};
use fid_surface::{ErrorCode, Outcome};
use std::path::{Path, PathBuf};

const VERIFY: &str = "journal.verify_chain@1";
const LIST: &str = "journal.list_entries@1";

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn open(base: &Path, mode: OpenMode) -> Track {
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    tracker(h.into_transport())
}

/// Two groups and a part: three entries. The hash of the last.
fn three_entries(t: &mut Track) -> String {
    let mut head = None;
    for (command, field, text) in
        [("create_group", "name", "a"), ("create_part", "label", "P"), ("create_group", "name", "b")]
    {
        let envelope = send(t, &format!("project.{command}@1"), obj(&[(field, s(text))]));
        assert_eq!(envelope.outcome, Outcome::Committed, "{envelope:?}");
        head = envelope.journal_entry_hash;
    }
    head.unwrap().to_string()
}

fn read(t: &mut Track, command: &str, params: &[(&str, CValue)]) -> CValue {
    let envelope = send(t, command, obj(params));
    assert_eq!(envelope.outcome, Outcome::Computed, "{envelope:?}");
    envelope.result.unwrap()
}

/// The sequence numbers of a page.
fn seqs(page: &CValue) -> Vec<String> {
    let CValue::Obj(o) = page else { panic!() };
    let CValue::Arr(headers) = &o["headers"] else { panic!() };
    assert!(!o.contains_key("next"));
    headers.iter().map(|h| text_at(h, &["seq"]).unwrap()).collect()
}

fn ok(report: &CValue) -> bool {
    let CValue::Obj(o) = report else { panic!() };
    o["ok"] == CValue::Bool(true)
}

/// The file of the payload of entry `seq`.
fn payload_file(dir: &Path, seq: i64) -> PathBuf {
    let store = Store::open(dir, OpenMode::Read).unwrap();
    let digest: String = store
        .read(|conn| {
            conn.query_row(
                "SELECT eb.digest FROM entry_blobs eb JOIN entries e ON e.hash = eb.entry_hash \
                 WHERE e.seq = ?1 AND eb.role = 'payload'",
                [seq],
                |r| r.get(0),
            )
        })
        .unwrap();
    store.blobs().path_of(&fid_types::Digest::parse(&digest).unwrap())
}

#[test]
fn ac15_the_chain_verifies_and_its_entries_are_listed() {
    let base = temp_dir("history");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let head = three_entries(&mut t);
    let params = obj(&[("name", s("trial/a")), ("from", s(&head))]);
    assert_eq!(send(&mut t, "journal.create_branch@1", params).outcome, Outcome::Committed);
    drop(t);
    let before = all_headers(&dir);

    for mode in [OpenMode::Write, OpenMode::Read] {
        let mut t = open(&base, mode);
        let report = read(&mut t, VERIFY, &[]);
        assert!(ok(&report), "{report:?}");
        let counted = ["entries", "without_payload"].map(|f| text_at(&report, &["checked", f]).unwrap());
        // The session header and four commands.
        assert_eq!(counted, ["5", "0"], "{mode:?}");
        assert_eq!(text_at(&report, &["anchor", "kind"]).as_deref(), Some("genesis"));

        let CValue::Obj(all) = read(&mut t, LIST, &[]) else { panic!() };
        assert_eq!(all["headers"], CValue::Arr(before.clone()));
        let groups = [("command", s("project.create_group@1"))];
        assert_eq!(seqs(&read(&mut t, LIST, &groups)), ["2", "4"]);
        assert_eq!(seqs(&read(&mut t, LIST, &[("from_seq", s("2")), ("to_seq", s("3"))])), ["2", "3"]);
        assert_eq!(seqs(&read(&mut t, LIST, &[("principal_kind", s("agent"))])), [] as [&str; 0]);
        // A branch on which nothing was written yet, and one that nobody made.
        assert_eq!(seqs(&read(&mut t, LIST, &[("branch", s("trial/a"))])), [] as [&str; 0]);
        let refused = send(&mut t, LIST, obj(&[("branch", s("trial/b"))]));
        assert_eq!(refused.error.unwrap().code, ErrorCode::NotFound);
        // Only a head that the caller trusts could anchor a later start, and no parameter names one.
        let refused = send(&mut t, VERIFY, obj(&[("from_seq", s("2"))]));
        assert_eq!(refused.error.unwrap().code, ErrorCode::ValidationError);
    }
    assert_eq!(all_headers(&dir), before);
}

/// A session that only reads sees what another process has written since it was opened.
#[test]
fn ac15_a_reader_sees_what_is_written_meanwhile() {
    let base = temp_dir("history-meanwhile");
    new_project(&base);
    let mut writer = open(&base, OpenMode::Write);
    let mut reader = open(&base, OpenMode::Read);
    // The first three entries of the writer have its session header before them.
    for seen in ["0", "4", "7"] {
        let report = read(&mut reader, VERIFY, &[]);
        assert!(ok(&report));
        assert_eq!(text_at(&report, &["checked", "entries"]).as_deref(), Some(seen));
        assert_eq!(seqs(&read(&mut reader, LIST, &[])).len().to_string(), seen);
        three_entries(&mut writer);
    }
}

/// An agent is shown the entries as they are. Only names that somebody chose are marked.
#[test]
fn ac15_an_agent_can_read_the_list() {
    let base = temp_dir("history-agent");
    new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    three_entries(&mut t);
    let listed = read(&mut t, LIST, &[]);
    let defs = fid_compose::workspace_defs().unwrap();
    let schema = &defs.iter().find(|d| d.id == "journal.list_entries").unwrap().result_schema;
    let shown = fid_mcp::taint::taint_value(&listed, schema);

    let mut marked = std::collections::BTreeSet::new();
    differences("", &listed, &shown, &mut marked);
    let names = [
        "/headers/*/branch",
        "/headers/*/command/outputs/*/entity",
        "/headers/*/session/app_version",
        "/headers/*/session/session_id",
        "/headers/*/time/sync",
    ];
    assert_eq!(marked.iter().map(String::as_str).collect::<Vec<_>>(), names);
}

/// Where `shown` is not what `value` is, with `*` for the place in a list.
fn differences(at: &str, value: &CValue, shown: &CValue, found: &mut std::collections::BTreeSet<String>) {
    match (value, shown) {
        (CValue::Obj(a), CValue::Obj(b)) => {
            assert_eq!(a.len(), b.len());
            for (key, v) in a {
                differences(&format!("{at}/{key}"), v, &b[key], found);
            }
        }
        (CValue::Arr(a), CValue::Arr(b)) => {
            assert_eq!(a.len(), b.len());
            a.iter().zip(b).for_each(|(v, w)| differences(&format!("{at}/*"), v, w, found));
        }
        _ if value != shown => {
            found.insert(at.to_string());
        }
        _ => {}
    }
}

/// A payload changed on disk while the project is open is found by the check, which names the
/// entry. The project does not open again, so a later session cannot run the check.
#[test]
fn ac15_a_changed_payload_is_found() {
    let base = temp_dir("history-damage");
    let dir = new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    three_entries(&mut t);
    assert!(ok(&read(&mut t, VERIFY, &[])));

    let file = payload_file(&dir, 2);
    let mut bytes = std::fs::read(&file).unwrap();
    let last = bytes.len() - 2;
    bytes[last] ^= 1;
    std::fs::remove_file(&file).unwrap();
    std::fs::write(&file, bytes).unwrap();

    let report = read(&mut t, VERIFY, &[]);
    assert!(!ok(&report));
    let found = ["stream", "seq", "kind"].map(|f| text_at(&report, &["failure", f]).unwrap());
    assert_eq!(found, ["record", "2", "blob"], "{report:?}");
    drop(t);

    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    assert!(h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Read).is_err());
}

/// AC-17 (D-077): a session header before the first entry of each session that writes, a `close`
/// checkpoint after its last if none of the last 256 entries has one, and neither for a session that
/// commits nothing.
#[test]
fn ac17_a_session_that_writes_has_a_header_and_a_checkpoint() {
    let base = temp_dir("session");
    let dir = new_project(&base);
    let checkpoints = || {
        let store = Store::open(&dir, OpenMode::Read).unwrap();
        let bodies: Vec<Vec<u8>> = store
            .read(|conn| {
                let mut st = conn.prepare("SELECT body FROM checkpoints WHERE stream = 'record' ORDER BY id")?;
                let rows = st.query_map([], |r| r.get(0))?;
                rows.collect()
            })
            .unwrap();
        bodies.iter().map(|b| fid_journal::Checkpoint::from_bytes(b).unwrap()).collect::<Vec<_>>()
    };
    let part = |t: &mut Track, label: &str| {
        let made = send(t, "project.create_part@1", obj(&[("label", s(label))]));
        assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    };
    // What commits nothing leaves nothing: a read, a refusal and a dry run.
    let mut t = open(&base, OpenMode::Write);
    read(&mut t, LIST, &[]);
    assert_eq!(send(&mut t, "project.create_revision@1", obj(&[("part", s("none"))])).outcome, Outcome::Failed);
    assert_eq!(send(&mut t, "journal.undo@1", obj(&[])).outcome, Outcome::Failed);
    drop(t);
    assert_eq!((all_headers(&dir), checkpoints()), (vec![], vec![]));

    let mut t = open(&base, OpenMode::Write);
    part(&mut t, "A");
    part(&mut t, "B");
    drop(t);
    drop(open(&base, OpenMode::Write));
    let mut t = open(&base, OpenMode::Write);
    part(&mut t, "C");
    drop(t);

    let all = all_headers(&dir);
    let kinds: Vec<_> = all.iter().map(|h| text_at(h, &["kind"]).unwrap()).collect();
    assert_eq!(kinds, ["session_header", "command", "command", "session_header", "command"]);
    for at in [0, 3] {
        let (header, command) = (&all[at], &all[at + 1]);
        assert_eq!(text_at(header, &["session", "app_version"]).as_deref(), Some(env!("CARGO_PKG_VERSION")));
        for digest in ["registry", "kernel"] {
            let path = ["manifests", digest];
            assert_eq!(text_at(header, &path), text_at(command, &path));
        }
        // The program writes it, whoever sent the command.
        assert_eq!(text_at(header, &["principal", "kind"]).as_deref(), Some("system"));
        assert_eq!(text_at(command, &["principal", "kind"]).as_deref(), Some("script"));
        // It is no state of the project: the command follows the state before it.
        assert_eq!(text_at(header, &["logical_parent"]), None);
    }
    let hash = |at: usize| text_at(&all[at], &["hash"]);
    let parents: Vec<_> = [1, 2, 4].map(|at: usize| text_at(&all[at], &["logical_parent"])).to_vec();
    assert_eq!(parents, [None, hash(1), hash(2)]);

    let found = checkpoints();
    let places: Vec<_> = found.iter().map(|c| (c.seq, c.reason.as_str(), Some(c.head.to_string()))).collect();
    assert_eq!(places, [(3, "close", hash(2))], "the second session is too close to the first");
    let store = Store::open(&dir, OpenMode::Read).unwrap();
    let report = fid_journal::verify_store(&store, "record", &Default::default()).unwrap();
    assert!(report.failure.is_none(), "{report:?}");
    assert_eq!((report.checked.entries, report.checked.checkpoints), (5, 1));
    assert_eq!((report.checked.last_checkpoint, report.checked.after_checkpoint), (Some(3), Some(2)));
    drop(store);

    // The next one is due when 256 entries have come after the checkpoint at 3, not before.
    let mut t = open(&base, OpenMode::Write);
    (0..252).for_each(|i| part(&mut t, &format!("P{i}")));
    drop(t);
    assert_eq!((all_headers(&dir).len(), checkpoints().len()), (258, 1));
    let mut t = open(&base, OpenMode::Write);
    part(&mut t, "last");
    drop(t);
    assert_eq!(checkpoints().iter().map(|c| c.seq).collect::<Vec<_>>(), [3, 260]);
}

/// `CORE.JRN.CHAIN.APPEND`, a write that the disk refuses: the session goes on, and what its answer says can be done.
#[test]
fn a_step_that_the_disk_refused_can_be_sent_again() {
    let base = temp_dir("history-no-room");
    new_project(&base);
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let group = |t: &mut Track, name: &str| send(t, "project.create_group@1", obj(&[("name", s(name))]));
    let made = group(&mut t, "before");
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    let (blobs, away) = (base.join("p/blobs/sha256"), base.join("p/blobs/away"));
    std::fs::rename(&blobs, &away).unwrap();
    std::fs::write(&blobs, "in the way").unwrap();
    let refused = group(&mut t, "again");
    let said = refused.error.as_ref().unwrap_or_else(|| panic!("{refused:?}")).message.clone();
    assert!(said.contains("this step was not saved") && said.contains("the step can be made again"), "{said}");
    let read = send(&mut t, LIST, obj(&[]));
    assert_eq!(read.outcome, Outcome::Computed, "{read:?}");
    std::fs::remove_file(&blobs).unwrap();
    std::fs::rename(&away, &blobs).unwrap();
    let again = group(&mut t, "again");
    assert_eq!(again.outcome, Outcome::Committed, "{again:?}");
    std::fs::remove_dir_all(&base).unwrap();
}
