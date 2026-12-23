//! AC-10 to AC-12 of spec node CORE.RPL.EXEC.REPORT: a project made by the program is damaged in every
//! place, one at a time, and no replay of it is a match unless the place is on a written list.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue, MAX_DEPTH};
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_store::{OpenMode, ProjectLocation, Store};
use fid_surface::{ErrorCode, Outcome};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// The columns that do not count, from the Design of the spec node: a change may leave `IDENTICAL`.
/// A table without a column stands for all of its columns and rows; `gone` is a removed row.
const DO_NOT_COUNT: [(&str, &str); 11] = [
    ("entries", "cut after the last checkpoint"),
    ("checkpoints", "id"),
    ("checkpoints", "gone"),
    // Of its body only the reason and the time, which say nothing about the journal.
    ("checkpoints", "body.reason"),
    ("checkpoints", "body.time"),
    // An older entry of the same branch, or no row: the table is only a cache.
    ("heads", "an older entry"),
    ("heads", "gone"),
    ("idempotency", ""),
    ("settings_current", ""),
    ("snapshots", ""),
    ("anchors", ""),
];

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn run(t: &mut Track, command: &str, params: &[(&str, CValue)]) -> String {
    let e = send(t, command, obj(params));
    assert_eq!(e.outcome, Outcome::Committed, "{command}: {e:?}");
    e.result.and_then(|r| text_at(&r, &["element"])).unwrap_or_default()
}

fn points(t: &mut Track, name: &str) -> String {
    let row = |i: u32| {
        let a = f64::from(i) * 0.26;
        CValue::Arr([0.01 * a.cos(), 0.01 * a.sin(), 1e-7 * f64::from(i % 3)].map(CValue::Num).to_vec())
    };
    run(t, "geo.create_point_set@1", &[("name", s(name)), ("points", CValue::Arr((0..24).map(row).collect()))])
}

fn script(base: &Path) -> Track {
    let root = |id: &str, kind: &str, path: &Path| {
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(path.to_str().unwrap()))])
    };
    let roots = [root("work", "export", base), root("src", "import", &base.join("in"))];
    let roots = fid_bus::policy::fs::Roots::from_value(&CValue::Arr(roots.to_vec())).unwrap();
    let mut h = host(plain_host(), PortKind::Cli, roots);
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

/// Three sessions: a file, a cloud and its chunks, whose entry names blobs; an undo and another cloud; the
/// confirmation of a person and a change by them.
fn project(base: &Path) -> PathBuf {
    std::fs::create_dir(base.join("in")).unwrap();
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf/component.3mf");
    std::fs::copy(file, base.join("in/component.3mf")).unwrap();
    let h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    let made = [("target", s("root:work/p")), ("label", s("Housing"))];
    run(&mut tracker(h.into_transport()), "project.create_project@1", &made);
    let dir = base.join("p");
    {
        let mut t = script(base);
        run(&mut t, "import.mesh_3mf@1", &[("source", s("root:src/component.3mf"))]);
        let ring = points(&mut t, "ring");
        let p = [("to", s("chunked")), ("element", s(&ring)), ("max_chunk_points", CValue::Num(8.0))];
        run(&mut t, "geo.convert_chunks@1", &p);
    }
    {
        let mut t = script(base);
        points(&mut t, "gone");
        run(&mut t, "journal.undo@1", &[]);
    }
    let mut person = host(confirming_host(), PortKind::Cli, roots("work", "export", base));
    person.confirm_human().unwrap();
    person.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    let mut t = tracker(person.into_transport());
    run(&mut t, "project.create_part@1", &[("label", s("P"))]);
    run(&mut t, "project.create_part@1", &[("label", s("Q"))]);
    dir
}

/// Every file of the project as it is.
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        let (path, target) = (e.path(), to.join(e.file_name()));
        if path.is_dir() {
            copy_dir(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

/// Replays the project `base/p`. `None`: the program does not even open it.
fn replay(program: &Composition, base: &Path, branch: Option<&str>) -> Option<CValue> {
    let mut h =
        InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", base), program.clone()).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Read).ok()?;
    let params: Vec<_> = branch.map(|b| ("branch", s(b))).into_iter().collect();
    let e = send(&mut tracker(h.into_transport()), "journal.replay_exact@1", obj(&params));
    // A question for a branch that has no entries any more is an error of the caller.
    if let (None, Some(error)) = (&e.result, &e.error) {
        let caller = [ErrorCode::NotFound, ErrorCode::ValidationError].contains(&error.code);
        assert!(caller, "an open project gives no report: {error:?}");
    }
    e.result
}

fn at(v: &CValue, path: &[&str]) -> String {
    text_at(v, path).unwrap_or_else(|| panic!("no {path:?} in {v:?}"))
}

/// Runs `all` on the database of a project past the program, without its triggers and constraints. Says
/// whether that worked.
fn raw(dir: &Path, all: &[String]) -> bool {
    let (location, lock) = ProjectLocation::open(dir, OpenMode::Write).unwrap();
    let db = fid_store::schema::open_write(&location, &lock.unwrap()).unwrap();
    let c = db.connection();
    let triggers: Vec<(String, String)> = c
        .prepare("SELECT name, sql FROM sqlite_master WHERE type = 'trigger'")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for (name, _) in &triggers {
        c.execute_batch(&format!("DROP TRIGGER {name}")).unwrap();
    }
    c.execute_batch("PRAGMA foreign_keys = OFF; PRAGMA ignore_check_constraints = ON").unwrap();
    let out = all.iter().all(|sql| c.execute(sql, []).is_ok());
    for (_, create) in &triggers {
        c.execute_batch(create).unwrap();
    }
    out
}

/// A row as SQL: its table, what finds it, and its columns with their values.
struct Found {
    table: String,
    place: String,
    columns: Vec<(String, String)>,
}

fn rows(dir: &Path) -> Vec<Found> {
    let store = Store::open(dir, OpenMode::Read).unwrap();
    let read = store.read(|c| {
        let texts = |sql: &str| -> Vec<String> {
            c.prepare(sql).unwrap().query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
        };
        let mut out = Vec::new();
        for table in texts("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'") {
            let names = texts(&format!("SELECT name FROM pragma_table_info('{table}')"));
            let quoted: Vec<String> = names.iter().map(|n| format!("quote({n})")).collect();
            let mut st = c.prepare(&format!("SELECT {} FROM {table}", quoted.join(", "))).unwrap();
            let all: Vec<Vec<String>> = st
                .query_map([], |r| (0..names.len()).map(|i| r.get(i)).collect())
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            for values in all {
                let columns: Vec<(String, String)> = names.iter().cloned().zip(values).collect();
                let place: Vec<String> = columns.iter().map(|(n, v)| format!("{n} IS {v}")).collect();
                out.push(Found { table: table.clone(), place: place.join(" AND "), columns });
            }
        }
        Ok(out)
    });
    read.unwrap()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

/// One digit or letter changed, so that a digest stays a digest and a number a number.
fn turned(text: &str) -> String {
    let mut out: Vec<char> = text.chars().collect();
    let last = out.iter().rposition(char::is_ascii_alphanumeric);
    match last {
        Some(i) => out[i] = if out[i] == '1' { '2' } else { '1' },
        None => out.push('1'),
    }
    out.into_iter().collect()
}

/// Other values for the value `sql` of the column `name`: `(what, value)`.
fn others(name: &str, sql: &str) -> Vec<(String, String)> {
    let plain = |v: String| (name.to_string(), v);
    if let Ok(n) = sql.parse::<i64>() {
        return vec![plain((n + 100).to_string()), plain("NULL".to_string())];
    }
    if let Some(blob) = sql.strip_prefix("X'").and_then(|t| t.strip_suffix('\'')) {
        let bytes = unhex(blob);
        let mut cut = bytes.clone();
        cut.pop();
        let mut out = vec![plain(format!("X'{}'", hex(&cut))), plain("X''".to_string())];
        out.push(plain(format!("CAST({sql} AS TEXT)")));
        // Each member of a document by itself, still a document.
        if let Ok(CValue::Obj(fields)) = parse_with_limits(&bytes, 1 << 24, MAX_DEPTH) {
            for (key, value) in &fields {
                let mut without = fields.clone();
                without.remove(key);
                let mut changed = vec![without];
                if let CValue::Str(t) = value {
                    // Another reason that exists, and another second.
                    let other = match (key.as_str(), t.as_str()) {
                        ("reason", "close") => "export".to_string(),
                        ("time", t) => t.replacen("0Z", "1Z", 1).replacen("5Z", "6Z", 1).replacen("9Z", "8Z", 1),
                        (_, t) => turned(t),
                    };
                    let mut with = fields.clone();
                    with.insert(key.clone(), CValue::Str(other));
                    changed.push(with);
                }
                for fields in changed {
                    let bytes = to_canonical_bytes(&CValue::Obj(fields)).unwrap();
                    out.push((format!("{name}.{key}"), format!("X'{}'", hex(&bytes))));
                }
            }
        }
        return out;
    }
    let text = sql.trim_matches('\'');
    vec![
        plain(format!("'{}'", turned(text))),
        plain("NULL".to_string()),
        plain("''".to_string()),
        plain(format!("CAST({sql} AS BLOB)")),
    ]
}

type Change = Box<dyn Fn(&Path) -> bool + Send + Sync>;

/// What is damaged: its table and column, a text for a message, and the change, which says whether it
/// could be made.
struct Case {
    table: String,
    column: String,
    text: String,
    change: Change,
}

fn case(table: &str, column: &str, text: impl Into<String>, change: Change) -> Case {
    Case { table: table.to_string(), column: column.to_string(), text: text.into(), change }
}

fn sql(all: Vec<String>) -> Change {
    Box::new(move |dir| raw(dir, &all))
}

/// Projects of one place that no session opens and that go to the process of the verifier, which opens
/// none. It takes a second for each.
fn enough(table: &str) -> usize {
    if matches!(table, "payload" | "entries") {
        6
    } else {
        2
    }
}

type Places = BTreeSet<(String, String)>;

/// Runs each case on its own copy of `dir`, as a whole and for the branch by its name: the two differ in
/// what they list. Returns the places whose damage left `IDENTICAL`, and what is wrong.
fn try_all(program: &Composition, base: &Path, dir: &Path, cases: &[Case]) -> (Places, Vec<String>) {
    let next = AtomicUsize::new(0);
    let (identical, bad) = (Mutex::new(BTreeSet::new()), Mutex::new(Vec::new()));
    let (refused, seen) = (Mutex::new(BTreeMap::new()), Mutex::new(BTreeSet::new()));
    let judge = |case: &Case, report: &CValue, how: &str| {
        let key = (case.table.clone(), case.column.clone());
        seen.lock().unwrap().insert(key.clone());
        let name = format!("{}.{} {} {how}", case.table, case.column, case.text);
        match at(report, &["aggregate"]).as_str() {
            "IDENTICAL" => {
                identical.lock().unwrap().insert(key);
            }
            // It has to say what it is, not only that it is no match.
            "NOT_REPLAYABLE"
                if at(report, &["counts", "divergent"]) == "0" && text_at(report, &["journal", "reason"]).is_some() => {
            }
            _ => bad.lock().unwrap().push(format!("{name}: {report:.600?}")),
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(case) = cases.get(i) else { break };
                let base = base.join(format!("case-{i}"));
                std::fs::create_dir(&base).unwrap();
                let copy = base.join("p");
                copy_dir(dir, &copy);
                if (case.change)(&copy) {
                    let opened = [None, Some("main")].map(|branch| {
                        let report = replay(program, &base, branch)?;
                        judge(case, &report, &format!("with {branch:?}"));
                        Some(())
                    });
                    let key = (case.table.clone(), case.column.clone());
                    let before = opened[0].is_none().then(|| {
                        let mut refused = refused.lock().unwrap();
                        let n = refused.entry(key).or_insert(0);
                        *n += 1;
                        *n
                    });
                    if before.is_some_and(|n| n <= enough(&case.table)) {
                        let report = worker(&copy, &base.join("fid-replay-0"), &[]);
                        if let Some(report) = report {
                            judge(case, &report, "in the process");
                        }
                    }
                }
                std::fs::remove_dir_all(&base).unwrap();
            });
        }
    });
    let seen = seen.into_inner().unwrap();
    for case in cases {
        let key = (case.table.clone(), case.column.clone());
        // The program opens no database of a version that it does not know.
        assert!(seen.contains(&key) || key.0 == "schema_meta", "no replay has seen a change of {key:?}");
    }
    (identical.into_inner().unwrap(), bad.into_inner().unwrap())
}

fn payload_row(dir: &Path, seq: i64) -> (String, Vec<u8>) {
    let store = Store::open(dir, OpenMode::Read).unwrap();
    let sql = "SELECT b.digest FROM entry_blobs b JOIN entries e ON e.hash = b.entry_hash \
               WHERE b.role = 'payload' AND e.seq = ?1";
    let digest: String = store.read(|c| c.query_row(sql, [seq], |r| r.get(0))).unwrap();
    let bytes = std::fs::read(store.blobs().path_of(&fid_types::Digest::parse(&digest).unwrap())).unwrap();
    (digest, bytes)
}

/// Writes `payload` as a blob and lets the row of `old` name it.
fn repoint(dir: &Path, old: &str, payload: &CValue) -> bool {
    let bytes = to_canonical_bytes(payload).unwrap();
    let store = Store::open(dir, OpenMode::Read).unwrap();
    let blobs = fid_store::cas::BlobStore::open(store.blobs().root()).unwrap();
    let new = blobs.put_bytes(&bytes, Default::default()).unwrap().digest();
    drop(store);
    raw(dir, &[format!("UPDATE entry_blobs SET digest = '{new}' WHERE digest = '{old}'")])
}

/// SQL that takes the entries `which` out with their rows.
fn remove(which: &str) -> Vec<String> {
    vec![
        format!("DELETE FROM entry_blobs WHERE entry_hash IN (SELECT hash FROM entries WHERE seq {which})"),
        format!("DELETE FROM heads WHERE entry_hash IN (SELECT hash FROM entries WHERE seq {which})"),
        format!("DELETE FROM entries WHERE seq {which}"),
    ]
}

/// AC-11, in the process that `journal.replay_verify@1` starts.
#[test]
fn covered_damage_is_named_by_the_verifier() {
    let base = temp_dir("replay-worker-damage");
    let dir = project(&base);
    let sound = worker(&dir, &base.join("fid-replay-0"), &[]).unwrap();
    assert_eq!(at(&sound, &["aggregate"]), "IDENTICAL", "{sound:?}");
    let says = |report: &CValue| {
        let CValue::Obj(o) = report else { panic!() };
        format!("{:?}", o["does_not_show"])
    };
    assert_eq!(at(&sound, &["journal", "after_checkpoint"]), "7");
    let words = says(&sound);
    for part in ["copied from the recording", "were not", "No signature", "7 entries follow the last checkpoint"] {
        assert!(words.contains(part), "{part}: {words}");
    }
    assert!(!words.contains("Only the span"), "{words}");
    let head = at(&sound, &["head"]);
    let part = worker(&dir, &base.join("fid-replay-1"), &[("from_seq", s("8")), ("trusted_head", s(&head))]).unwrap();
    assert_eq!(at(&part, &["aggregate"]), "IDENTICAL", "{part:?}");
    let words = says(&part);
    assert!(words.contains("Only the span was replayed") && !words.contains("cut from the end"), "{words}");
    // The hash of an earlier entry, or another one, tells nothing about the end.
    let CValue::Obj(all) = &part else { panic!() };
    let CValue::Arr(entries) = &all["entries"] else { panic!() };
    let (seq, early) = (at(&entries[0], &["seq"]), at(&entries[0], &["entry"]));
    for (i, (to, trusted, says_so)) in [(&seq, &early, "same"), (&seq, &head, "other")].into_iter().enumerate() {
        let query = [("to_seq", s(to)), ("trusted_head", s(trusted))];
        let report = worker(&dir, &base.join(format!("fid-replay-early-{i}")), &query).unwrap();
        assert_eq!(at(&report, &["trusted_head"]), says_so, "{report:?}");
        assert!(says(&report).contains("cut from the end"), "{report:?}");
    }
    let unknown = [("kernel", s(&format!("sha256:{}", "1".repeat(64))))];
    let report = worker(&dir, &base.join("fid-replay-kernel"), &unknown).unwrap();
    assert!(says(&report).contains("The journal was not checked"), "{report:?}");
    assert!(at(&report, &["journal", "reason"]).contains("kernel"), "{report:?}");

    let header = |seq: i64, change: fn(&mut BTreeMap<String, CValue>)| -> Change {
        let (old, bytes) = payload_row(&dir, seq);
        let CValue::Obj(mut fields) = parse_with_limits(&bytes, 1 << 24, MAX_DEPTH).unwrap() else { panic!() };
        change(&mut fields);
        Box::new(move |d| repoint(d, &old, &CValue::Obj(fields.clone())))
    };
    let other_identity = |o: &mut BTreeMap<String, CValue>| {
        o.insert("identity".to_string(), obj(&[("name", CValue::Str("somebody".to_string()))]));
    };
    let empty = |o: &mut BTreeMap<String, CValue>| *o = BTreeMap::from([("salts".to_string(), obj(&[]))]);
    let other_args = |o: &mut BTreeMap<String, CValue>| {
        let Some(CValue::Obj(args)) = o.get_mut("args") else { panic!() };
        args.insert("name".to_string(), CValue::Str("other".to_string()));
    };
    // What is done, the entry that has to be named, and the reason.
    let cases: Vec<(&str, Change, &str, &str)> = vec![
        ("the end is cut off below a checkpoint", sql(remove("> 4")), "6", "checkpoint/truncated"),
        ("an entry between two others is gone", sql(remove("= 11")), "11", "sequence/gap"),
        ("the header of a session has another person", header(1, other_identity), "1", "blob/payload_mismatch"),
        ("the header of a session is empty", header(7, empty), "7", "blob/payload_mismatch"),
        ("a confirmation has another person", header(11, other_identity), "11", "blob/payload_mismatch"),
        ("a command has other parameters", header(8, other_args), "8", "blob/payload_mismatch"),
    ];
    for (i, (what, change, seq, why)) in cases.into_iter().enumerate() {
        let copy = base.join(format!("copy-{i}"));
        copy_dir(&dir, &copy);
        assert!(change(&copy), "{what}");
        for (branch, more) in [("no", vec![]), ("main", vec![("branch", s("main"))])] {
            let report = worker(&copy, &base.join(format!("fid-replay-{i}-{branch}")), &more).unwrap();
            assert_eq!(at(&report, &["aggregate"]), "NOT_REPLAYABLE", "{what}: {report:?}");
            assert_eq!(at(&report, &["counts", "divergent"]), "0", "{what}: {report:?}");
            assert_eq!(at(&report, &["journal", "state"]), "damaged", "{what}: {report:?}");
            assert_eq!(at(&report, &["journal", "seq"]), seq, "{what}: {report:?}");
            assert!(at(&report, &["journal", "reason"]).contains(why), "{what}: {report:?}");
        }
    }
}

/// AC-10 and AC-11.
#[test]
fn damage_in_any_place_is_no_match_and_no_difference() {
    let base = temp_dir("replay-damage");
    let dir = project(&base);
    let program = Composition::workspace().unwrap();
    let sound = replay(&program, &base, None).unwrap();
    assert_eq!(at(&sound, &["aggregate"]), "IDENTICAL", "{sound:?}");
    assert_eq!(at(&sound, &["journal", "state"]), "sound");

    // Rows in the tables that this work does not fill.
    let at_entry = |seq: u64| format!("(SELECT hash FROM entries WHERE seq = {seq})");
    let digest = format!("'sha256:{}'", "0".repeat(64));
    let filled = [
        format!(
            "INSERT INTO idempotency (branch, key, args_digest, entry_hash, result_digest) \
             VALUES ('main', 'k', {digest}, {}, {digest})",
            at_entry(4)
        ),
        format!("INSERT INTO settings_current (key, value, entry_hash) VALUES ('a.b', X'31', {})", at_entry(4)),
        format!(
            "INSERT INTO snapshots (entry_hash, format_version, state_digest, content_digest, size) \
             VALUES ({}, 1, {digest}, {digest}, 0)",
            at_entry(4)
        ),
        "INSERT INTO anchors (checkpoint_id, kind, body) SELECT min(id), 'x', X'31' FROM checkpoints".to_string(),
        // Another one, which no anchor names.
        "INSERT INTO checkpoints (stream, entry_hash, body) SELECT stream, entry_hash, body FROM checkpoints LIMIT 1"
            .to_string(),
    ];
    for sql in filled {
        assert!(raw(&dir, std::slice::from_ref(&sql)), "{sql}");
    }
    assert_eq!(at(&replay(&program, &base, None).unwrap(), &["aggregate"]), "IDENTICAL");

    let rows = rows(&dir);
    let last: i64 = rows.iter().filter(|r| r.table == "entries").count() as i64;
    assert!(last >= 10, "{last}");
    for table in ["entries", "entry_blobs", "checkpoints", "heads"] {
        assert!(rows.iter().any(|r| r.table == table), "no row in {table}");
    }
    let mut cases = Vec::new();
    // Each column of each row, and each row.
    for row in &rows {
        for (name, value) in &row.columns {
            for (what, other) in others(name, value) {
                if other != *value {
                    let text = format!("{value:.90} -> {other:.90}");
                    let update = format!("UPDATE {} SET {name} = {other} WHERE {}", row.table, row.place);
                    cases.push(case(&row.table, &what, text, sql(vec![update])));
                }
            }
        }
        let delete = format!("DELETE FROM {} WHERE {}", row.table, row.place);
        cases.push(case(&row.table, "gone", format!("{:.90}", row.place), sql(vec![delete])));
    }
    // Two rows of a table exchange what they say in a column that is not their key.
    let hash_of = |seq: i64| {
        let row = rows.iter().filter(|r| r.table == "entries").nth(seq as usize - 1).unwrap();
        row.columns.iter().find(|(n, _)| n == "hash").unwrap().1.clone()
    };
    for seq in 1..last {
        let head = format!("UPDATE heads SET entry_hash = {}", hash_of(seq));
        cases.push(case("heads", "an older entry", format!("entry {seq}"), sql(vec![head])));
    }
    // A row that no entry has written: another blob of the project, and no digest at all.
    let place = "SELECT e.hash FROM entries e WHERE e.seq =";
    for seq in 1..=last {
        for (role, digest) in [
            (
                "ref",
                format!("(SELECT digest FROM entry_blobs WHERE entry_hash = ({place} {seq}) AND role = 'payload')"),
            ),
            ("ref", "(SELECT digest FROM entry_blobs WHERE role = 'source')".to_string()),
            ("source", "(SELECT digest FROM entry_blobs WHERE role = 'ref' LIMIT 1)".to_string()),
            ("ref", "'sha256:zz'".to_string()),
            ("payload", "'sha256:12'".to_string()),
        ] {
            let add = format!(
                "INSERT INTO entry_blobs (entry_hash, role, digest) VALUES (({place} {seq}), '{role}', {digest})"
            );
            cases.push(case("entry_blobs", "added", format!("{seq} {role} {digest}"), sql(vec![add])));
        }
    }
    // Every blob.
    let blobs = {
        let mut out: Vec<PathBuf> = Vec::new();
        let mut open = vec![dir.join("blobs/sha256")];
        while let Some(d) = open.pop() {
            for e in std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
                if e.is_dir() {
                    open.push(e)
                } else {
                    out.push(e.strip_prefix(&dir).unwrap().to_path_buf())
                }
            }
        }
        out
    };
    assert!(blobs.len() > 12, "{}", blobs.len());
    for blob in blobs {
        let (gone, name) = (blob.clone(), format!("{blob:?}"));
        cases.push(case("blobs", "gone", &name, Box::new(move |d| std::fs::remove_file(d.join(&gone)).is_ok())));
        let change = move |d: &Path| {
            let mut bytes = std::fs::read(d.join(&blob)).unwrap();
            *bytes.last_mut().unwrap() ^= 1;
            std::fs::write(d.join(&blob), bytes).is_ok()
        };
        cases.push(case("blobs", "changed", &name, Box::new(change)));
    }
    // Another payload under its own digest, with a row that names it: every member of every entry.
    for seq in 1..=last {
        let (digest, bytes) = payload_row(&dir, seq);
        let CValue::Obj(fields) = parse_with_limits(&bytes, 1 << 24, MAX_DEPTH).unwrap() else { panic!() };
        let mut changed = vec![("empty".to_string(), obj(&[("salts", obj(&[]))]))];
        for key in fields.keys() {
            let mut without = fields.clone();
            without.remove(key);
            changed.push((format!("without {key}"), CValue::Obj(without)));
            let mut other = fields.clone();
            let mut empty = matches!(other[key], CValue::Obj(_)).then(|| obj(&[("x", s("y"))]));
            other.insert(key.clone(), empty.take().unwrap_or_else(|| CValue::Arr(vec![])));
            if other[key] != fields[key] {
                changed.push((format!("other {key}"), CValue::Obj(other)));
            }
        }
        for (what, payload) in changed {
            let (old, text) = (digest.clone(), format!("entry {seq} {what}"));
            cases.push(case("payload", "covered", text, Box::new(move |d| repoint(d, &old, &payload))));
        }
    }
    // The end of the journal is cut off, or one entry is, and a checkpoint above stays.
    let checkpoint: i64 = at(&sound, &["journal", "last_checkpoint"]).parse().unwrap();
    assert!(1 < checkpoint && checkpoint < last);
    for seq in 1..last {
        cases.push(case("entries", "taken out", format!("{seq}"), sql(remove(&format!("= {seq}")))));
        // Nothing in the project tells of a cut after the last checkpoint. The report says so.
        let column = if seq > checkpoint { "cut after the last checkpoint" } else { "cut" };
        cases.push(case("entries", column, format!("from {seq}"), sql(remove(&format!(">= {seq}")))));
    }

    let (identical, bad) = try_all(&program, &base, &dir, &cases);
    assert!(bad.is_empty(), "{} of {}: {:#?}", bad.len(), cases.len(), &bad[..bad.len().min(6)]);
    let listed = |(table, column): &(String, String)| {
        DO_NOT_COUNT.iter().any(|(t, c)| t == table && (c.is_empty() || c == column))
    };
    let unlisted: Vec<_> = identical.iter().filter(|k| !listed(k)).collect();
    assert!(unlisted.is_empty(), "{unlisted:?}");
    // Nothing is on the list that would be noticed.
    for (table, column) in DO_NOT_COUNT.iter().filter(|(_, c)| !c.is_empty()) {
        assert!(identical.contains(&(table.to_string(), column.to_string())), "{table}.{column} is noticed");
    }
}
