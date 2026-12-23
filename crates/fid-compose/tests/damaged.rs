//! What a damaged project still tells (D-134, part 2; spec node CORE.JRN.CHAIN.VERIFY, AC-10 to AC-12). The
//! project is made with commands and then changed behind the program's back, one thing at a time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_store::schema::open_write;
use fid_store::{OpenMode, ProjectLocation, Store};
use fid_surface::{Envelope, Outcome};
use std::path::{Path, PathBuf};

const VERIFY: &str = "journal.verify_chain@1";

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn new_host(base: &Path) -> InProcessHost {
    let root = |id: &str, kind: &str, path: &Path| {
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(path.to_str().unwrap()))])
    };
    let roots = [root("work", "export", base), root("src", "import", &base.join("in"))];
    host(plain_host(), PortKind::Cli, Roots::from_value(&CValue::Arr(roots.to_vec())).unwrap())
}

fn handle(name: &str) -> ProjectRef {
    ProjectRef::Handle(format!("root:work/{name}"))
}

/// A session as the command line and the agent's server open it.
fn session(base: &Path, name: Option<(&str, OpenMode)>) -> Track {
    let mut h = new_host(base).reading_damaged();
    if let Some((name, mode)) = name {
        h.open_project(handle(name), mode).unwrap();
    }
    tracker(h.into_transport())
}

fn run(t: &mut Track, command: &str, params: &[(&str, CValue)]) -> CValue {
    let e = send(t, command, obj(params));
    assert_eq!(e.outcome, Outcome::Committed, "{command}: {e:?}");
    e.result.unwrap_or(CValue::Null)
}

/// Changes the database as no command can: without its triggers.
fn sql(root: &Path, change: &str) {
    let (location, lock) = ProjectLocation::open(root, OpenMode::Write).unwrap();
    let db = open_write(&location, &lock.unwrap()).unwrap();
    let c = db.connection();
    let mut st = c.prepare("SELECT name, sql FROM sqlite_master WHERE type = 'trigger'").unwrap();
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap();
    let triggers: Vec<_> = rows.map(Result::unwrap).collect();
    drop(st);
    let drops: String = triggers.iter().map(|(name, _)| format!("DROP TRIGGER {name};")).collect();
    let makes: String = triggers.iter().map(|(_, sql)| format!("{sql};")).collect();
    c.execute_batch(&format!("PRAGMA foreign_keys=OFF;{drops}{change};{makes}")).unwrap();
}

fn rows(root: &Path, query: &str) -> Vec<(u64, String)> {
    let store = Store::open(root, OpenMode::Read).unwrap();
    let rows = store.read(|c| {
        let mut st = c.prepare(query)?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?.unsigned_abs(), r.get(1)?)))?;
        rows.collect()
    });
    rows.unwrap()
}

/// The entry of each command, in order.
fn commands(root: &Path) -> Vec<(u64, String)> {
    rows(
        root,
        "SELECT seq, json_extract(CAST(header AS TEXT), '$.command.id') FROM entries WHERE kind = 'command' ORDER BY seq",
    )
}

/// The file of the blob with `role` of entry `seq`.
fn blob(root: &Path, seq: u64, role: &str) -> PathBuf {
    let query = format!(
        "SELECT 0, digest FROM entry_blobs b JOIN entries e ON e.hash = b.entry_hash WHERE e.seq = {seq} AND role = '{role}'"
    );
    let digest = rows(root, &query).remove(0).1;
    let hex = digest.strip_prefix("sha256:").unwrap();
    root.join("blobs/sha256").join(&hex[..2]).join(&hex[2..4]).join(hex)
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to.join(entry.file_name()));
        } else {
            std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

fn cut(file: &Path) {
    let bytes = std::fs::read(file).unwrap();
    std::fs::write(file, &bytes[..bytes.len() / 2]).unwrap();
}

fn text(v: &CValue, path: &[&str]) -> String {
    text_at(v, path).unwrap_or_else(|| panic!("no {path:?} in {v:?}"))
}

fn member<'a>(v: &'a CValue, path: &[&str]) -> &'a CValue {
    path.iter().fold(v, |v, k| match v {
        CValue::Obj(o) => o.get(*k).unwrap_or_else(|| panic!("no {k} in {v:?}")),
        v => panic!("{k} of {v:?}"),
    })
}

fn items<'a>(v: &'a CValue, path: &[&str]) -> &'a [CValue] {
    match member(v, path) {
        CValue::Arr(items) => items,
        v => panic!("{v:?}"),
    }
}

/// The verification of the project `name`, which has to run whatever is damaged.
fn verify(base: &Path, name: &str) -> CValue {
    let e = send(&mut session(base, Some((name, OpenMode::Read))), VERIFY, obj(&[]));
    assert_eq!(e.outcome, Outcome::Computed, "{e:?}");
    e.result.unwrap()
}

/// What the list of damage says, as `kind/reason@sequence`.
fn damage(v: &CValue) -> Vec<String> {
    let one = |f: &CValue| {
        let seq = text_at(f, &["seq"]).unwrap_or_default();
        format!("{}/{}@{seq}", text(f, &["kind"]), text(f, &["reason"]))
    };
    items(v, &["damage", "first"]).iter().map(one).collect()
}

fn numbers(v: &CValue, path: &[&str]) -> Vec<u64> {
    items(v, path).iter().map(|n| text(n, &[]).parse().unwrap()).collect()
}

/// A case: its name, what it changes, and one failure that has to be named.
type Case<'a> = (&'a str, Box<dyn Fn(&Path) + 'a>, String);

struct Lab {
    base: PathBuf,
    /// The entries of the commands of the project `p`: create project, group, group inside it, import, group,
    /// group inside the second.
    at: Vec<u64>,
}

impl Lab {
    fn new(name: &str) -> Lab {
        let base = temp_dir(name);
        std::fs::create_dir(base.join("in")).unwrap();
        let mesh = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/io/mesh/tmf/cube_mm.3mf");
        std::fs::copy(mesh, base.join("in/cube.3mf")).unwrap();
        run(&mut session(&base, None), "project.create_project@1", &[("target", s("root:work/p")), ("label", s("P"))]);
        let mut t = session(&base, Some(("p", OpenMode::Write)));
        run(&mut t, "project.create_group@1", &[("name", s("A"))]);
        // A result as the program gives it names the group; its ID is read from the journal.
        let id = |n: usize| {
            let query = "SELECT seq, json_extract(CAST(header AS TEXT), '$.command.outputs[0].entity') FROM entries \
                         WHERE kind = 'command' ORDER BY seq";
            rows(&base.join("p"), query).remove(n).1
        };
        run(&mut t, "project.create_group@1", &[("name", s("in A")), ("parent", s(&id(1)))]);
        run(&mut t, "import.mesh_3mf@1", &[("source", s("root:src/cube.3mf"))]);
        run(&mut t, "project.create_group@1", &[("name", s("B"))]);
        run(&mut t, "project.create_group@1", &[("name", s("in in A")), ("parent", s(&id(2)))]);
        drop(t);
        let at = commands(&base.join("p")).into_iter().map(|(seq, _)| seq).collect();
        Lab { base, at }
    }

    /// A copy of the project with one thing changed.
    fn changed(&self, name: &str, change: impl FnOnce(&Path)) -> PathBuf {
        let (from, to) = (self.base.join("p"), self.base.join(name));
        let done = std::process::Command::new("cp").arg("-r").args([&from, &to]).status().unwrap();
        assert!(done.success());
        change(&to);
        to
    }
}

/// Changes one digit of the time in the header of entry `seq`.
fn break_header(root: &Path, seq: u64) {
    let from = r#"instr(CAST(header AS TEXT), '"mono_ns":"') + 11"#;
    let digit = format!("CASE substr(CAST(header AS TEXT), {from}, 1) WHEN '1' THEN '2' ELSE '1' END");
    sql(
        root,
        &format!(
            "UPDATE entries SET header = CAST(substr(CAST(header AS TEXT), 1, {from} - 1) || {digit} || \
             substr(CAST(header AS TEXT), {from} + 1) AS BLOB) WHERE seq = {seq}"
        ),
    );
}

/// AC-10: the walk goes on after each kind of damage, and what names a lost thing is found, also over several
/// steps and only there.
#[test]
fn every_damaged_entry_is_named_with_what_depends_on_it() {
    let lab = Lab::new("damaged-list");
    let sound = verify(&lab.base, "p");
    assert!(
        matches!(&sound, CValue::Obj(o) if o["ok"] == CValue::Bool(true) && !o.contains_key("damage")),
        "{sound:?}"
    );
    let [_, a, in_a, import, b, in_in_a] = lab.at[..] else { panic!("{:?}", lab.at) };

    lab.changed("one", |p| cut(&blob(p, a, "payload")));
    let v = verify(&lab.base, "one");
    assert_eq!(damage(&v), [format!("blob/corrupt@{a}")]);
    assert_eq!(numbers(&v, &["damage", "dependants", "first"]), [in_a, in_in_a]);
    assert_eq!(text(&v, &["failure", "seq"]), a.to_string());

    lab.changed("three", |p| {
        cut(&blob(p, a, "payload"));
        std::fs::remove_file(blob(p, import, "source")).unwrap();
        break_header(p, b);
    });
    let v = verify(&lab.base, "three");
    let want = [format!("blob/corrupt@{a}"), format!("blob/missing@{import}"), format!("hash/hash_mismatch@{b}")];
    assert_eq!(damage(&v), want);
    assert_eq!(text(&v, &["damage", "count"]), "3");
    assert_eq!(member(&v, &["damage", "complete"]), &CValue::Bool(true));
    // Nobody knows what the entry with the lost header wrote, so all after it on the branch counts, also the
    // header of the next session.
    assert_eq!(numbers(&v, &["damage", "dependants", "first"]), [vec![in_a], ((b + 1)..=in_in_a).collect()].concat());

    // An entry whose content is gone verifies, and what it wrote is lost all the same.
    lab.changed("gone", |p| std::fs::remove_file(blob(p, in_a, "payload")).unwrap());
    let v = verify(&lab.base, "gone");
    assert_eq!(member(&v, &["ok"]), &CValue::Bool(true));
    assert_eq!(numbers(&v, &["damage", "without_payload", "first"]), [in_a]);
    assert_eq!(numbers(&v, &["damage", "dependants", "first"]), [in_in_a]);
    assert_eq!(text(&v, &["damage", "count"]), "0");
}

/// AC-11: whatever is changed, the verification ends with a result whose first failure is in the list, and
/// nothing else is done to the project. A command that needs the state says what is damaged.
#[test]
fn the_verification_runs_on_every_project_whose_database_opens() {
    let lab = Lab::new("damaged-runs");
    let a = lab.at[1];
    let last = *lab.at.last().unwrap();
    let zero = format!("sha256:{}", "1".repeat(64));
    let cases: Vec<Case> = vec![
        ("payload_cut", Box::new(|p| cut(&blob(p, a, "payload"))), format!("blob/corrupt@{a}")),
        ("genesis_cut", Box::new(|p| cut(&blob(p, 2, "payload"))), "blob/corrupt@2".into()),
        ("session_cut", Box::new(|p| cut(&blob(p, 3, "payload"))), "blob/corrupt@3".into()),
        ("header", Box::new(|p| break_header(p, a)), format!("hash/hash_mismatch@{a}")),
        ("last_header", Box::new(|p| break_header(p, last)), format!("hash/hash_mismatch@{last}")),
        (
            "row_gone",
            Box::new(|p| sql(p, &format!("DELETE FROM entries WHERE seq = {a}"))),
            format!("sequence/gap@{a}"),
        ),
        (
            "hash",
            Box::new(|p| sql(p, &format!("UPDATE entries SET hash = '{zero}' WHERE seq = {a}"))),
            format!("hash/column_mismatch@{a}"),
        ),
        (
            "stream",
            Box::new(|p| sql(p, &format!("UPDATE entries SET stream = 'x' WHERE seq = {a}"))),
            format!("hash/column_mismatch@{a}"),
        ),
        (
            "kind",
            Box::new(|p| sql(p, &format!("UPDATE entries SET kind = 'event' WHERE seq = {a}"))),
            format!("hash/column_mismatch@{a}"),
        ),
        (
            "no_payload_row",
            Box::new(|p| {
                sql(
                    p,
                    &format!("DELETE FROM entry_blobs WHERE entry_hash = (SELECT hash FROM entries WHERE seq = {a})"),
                )
            }),
            format!("blob/payload_ref_missing@{a}"),
        ),
        // A value of another type is equal in the eyes of a reader and not in those of a query.
        (
            "branch_type",
            Box::new(|p| sql(p, &format!("UPDATE entries SET branch = CAST(branch AS BLOB) WHERE seq = {a}"))),
            format!("hash/column_mismatch@{a}"),
        ),
        (
            "kind_type",
            Box::new(|p| sql(p, &format!("UPDATE entries SET kind = CAST(kind AS BLOB) WHERE seq = {a}"))),
            format!("hash/column_mismatch@{a}"),
        ),
        (
            "header_type",
            Box::new(|p| sql(p, &format!("UPDATE entries SET header = CAST(header AS TEXT) WHERE seq = {a}"))),
            format!("hash/malformed@{a}"),
        ),
        (
            "two_payload_rows",
            Box::new(|p| {
                let first = "(SELECT hash FROM entries WHERE seq = 1)";
                let other = format!("(SELECT digest FROM entry_blobs WHERE role = 'payload' AND entry_hash = {first})");
                let of = format!("(SELECT hash FROM entries WHERE seq = {a})");
                sql(p, &format!("INSERT INTO entry_blobs (entry_hash, role, digest) SELECT {of}, 'payload', {other}"));
            }),
            format!("blob/payload_ref_duplicate@{a}"),
        ),
        (
            "branch",
            Box::new(|p| sql(p, &format!("UPDATE entries SET branch = 'x' WHERE seq = {a}"))),
            format!("hash/column_mismatch@{a}"),
        ),
        (
            "blob_folder",
            Box::new(|p| {
                let file = blob(p, lab.at[3], "source");
                std::fs::remove_file(&file).unwrap();
                std::fs::create_dir(&file).unwrap();
                cut(&blob(p, a, "payload"));
            }),
            format!("blob/corrupt@{}", lab.at[3]),
        ),
        (
            "too_many_rows",
            Box::new(|p| {
                let many = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 4100) \
                            INSERT INTO entry_blobs SELECT (SELECT hash FROM entries WHERE seq = 4), 'ref', \
                            'sha256:' || printf('%064x', i) FROM n";
                sql(p, many);
                cut(&blob(p, a, "payload"));
            }),
            "blob/bad_ref@4".into(),
        ),
        (
            "tail",
            Box::new(|p| sql(p, "DELETE FROM entries WHERE seq = (SELECT max(seq) FROM entries)")),
            "link/head_past_chain@".into(),
        ),
    ];
    let content = |root: &Path| {
        let query = "SELECT count(*), group_concat(hash || hex(header)) FROM (SELECT * FROM entries ORDER BY seq)";
        rows(root, query)
    };
    for (name, change, first) in &cases {
        let root = lab.changed(name, change);
        let before = content(&root);
        let v = verify(&lab.base, name);
        assert_eq!(member(&v, &["ok"]), &CValue::Bool(false), "{name}");
        let named = |d: &String| if *name == "tail" { d.starts_with(first.as_str()) } else { d == first };
        assert!(damage(&v).iter().any(named), "{name}: {:?}", damage(&v));
        let failure = member(&v, &["failure"]);
        assert!(items(&v, &["damage", "first"]).contains(failure), "{name}: {failure:?} is not in {:?}", damage(&v));
        let refused = send(&mut session(&lab.base, Some((name, OpenMode::Read))), "project.list_elements@1", obj(&[]));
        let said = refused.error.as_ref().unwrap_or_else(|| panic!("{name}: {refused:?}")).message.clone();
        // A lost end has its own words, for there is a way on (REQ-018).
        let what = if *name == "tail" { "the last entries of the project are lost" } else { "the project is damaged" };
        assert!(said.contains(what) && said.contains("fid journal verify-chain"), "{name}: {said}");
        let listed = send(
            &mut session(&lab.base, Some((name, OpenMode::Read))),
            "journal.list_entries@1",
            obj(&[("to_seq", s("1"))]),
        );
        assert_eq!(listed.outcome, Outcome::Computed, "{name}");
        let written = new_host(&lab.base).open_project(handle(name), OpenMode::Write);
        assert!(written.is_err(), "{name} opened for writing");
        assert_eq!(content(&root), before, "{name}");
    }
}

/// A list with a gap says so, and one of a damaged project comes with a warning, also without the entries that
/// are damaged.
#[test]
fn a_list_of_a_damaged_history_does_not_look_whole() {
    let lab = Lab::new("damaged-list");
    let a = lab.at[1];
    lab.changed("gap", |p| sql(p, &format!("DELETE FROM entries WHERE seq = {a}")));
    lab.changed("end", |p| sql(p, "DELETE FROM entries WHERE seq = (SELECT max(seq) FROM entries)"));
    let list = |name: &str, params: CValue| {
        let mut h = new_host(&lab.base).reading_damaged();
        h.open_project(handle(name), OpenMode::Read).unwrap();
        let transport = h.into_transport();
        assert!(transport.take_warnings().is_empty());
        let mut t = tracker(transport);
        let listed = send(&mut t, "journal.list_entries@1", params);
        (listed, t.transport().take_warnings().join("\n"))
    };
    let (listed, _) = list("gap", obj(&[]));
    assert_eq!(listed.outcome, Outcome::Failed);
    let said = listed.error.unwrap().message;
    assert!(said.contains("gap") && said.contains(&a.to_string()), "{said}");
    for (name, params) in [("gap", obj(&[("to_seq", s("2"))])), ("end", obj(&[]))] {
        let (listed, warned) = list(name, params);
        assert_eq!(listed.outcome, Outcome::Computed, "{name}: {listed:?}");
        assert!(warned.contains("may not be all of its history") && warned.contains("verify-chain"), "{warned}");
        // An agent sees no warning, so the answer says it as well.
        assert!(text(listed.result.as_ref().unwrap(), &["incomplete"]).contains("may be missing"), "{name}");
    }
    // Also where somebody asked for what is left, on every page and on one of a branch or of a command.
    let of_a_command = obj(&[("command", s("fit.ls_circle3@1"))]);
    let asked = [
        ("gap", obj(&[("to_seq", s("2"))])),
        ("end", obj(&[])),
        ("end", obj(&[("branch", s("main"))])),
        ("end", of_a_command),
    ];
    for (name, params) in asked {
        let listed = send(&mut rest(&lab.base, name).0, "journal.list_entries@1", params);
        assert_eq!(listed.outcome, Outcome::Computed, "{name}: {listed:?}");
        assert!(text(listed.result.as_ref().unwrap(), &["incomplete"]).contains("may be missing"), "{name}");
    }
    let (whole, warned) = list("p", obj(&[]));
    assert_eq!(warned, "");
    assert!(!matches!(whole.result, Some(CValue::Obj(o)) if o.contains_key("incomplete")));
}

/// AC-12: a row that names an entry which was never there.
#[test]
fn a_row_that_names_no_entry_is_damage() {
    let lab = Lab::new("damaged-rows");
    let none = format!("sha256:{}", "2".repeat(64));
    let cases = [
        (
            "blobs",
            format!("INSERT INTO entry_blobs VALUES ('{none}', 'ref', '{none}')"),
            "link/blob_row_without_entry@",
        ),
        ("head", format!("UPDATE heads SET entry_hash = '{none}'"), "link/head_past_chain@"),
        (
            "key",
            format!("INSERT INTO idempotency VALUES ('main', 'k', '{none}', '{none}', '{none}', NULL)"),
            "link/key_without_entry@",
        ),
        (
            "snapshot",
            format!("INSERT INTO snapshots VALUES (1, '{none}', 1, '{none}', '{none}', 1)"),
            "link/snapshot_without_entry@",
        ),
        (
            "setting",
            format!("INSERT INTO settings_current VALUES ('k', x'00', '{none}')"),
            "link/setting_without_entry@",
        ),
        ("checkpoint", format!("UPDATE checkpoints SET entry_hash = '{none}'"), "link/checkpoint_without_entry@"),
    ];
    let mut t = session(&lab.base, Some(("p", OpenMode::Write)));
    run(&mut t, "project.create_group@1", &[("name", s("before the checkpoint"))]);
    assert_eq!(send(&mut t, "project.close_project@1", obj(&[])).outcome, Outcome::Computed);
    drop(t);
    for (name, change, want) in &cases {
        lab.changed(name, |p| sql(p, change));
        let v = verify(&lab.base, name);
        assert_eq!(member(&v, &["ok"]), &CValue::Bool(false), "{name}");
        assert!(damage(&v).iter().any(|d| d == want), "{name}: {:?}", damage(&v));
    }
}

// ------------------------------------------------------------------ what is left (part 3)

/// A session of somebody who asked for what is left of `name`, and what a warning says of it.
fn rest(base: &Path, name: &str) -> (Track, String) {
    let mut h = new_host(base);
    h.reading_the_rest();
    h.open_project(handle(name), OpenMode::Read).unwrap_or_else(|e| panic!("{name}: {e}"));
    let transport = h.into_transport();
    let said = transport.take_warnings().join("\n");
    (tracker(transport), said)
}

/// The elements that a session lists, by ID.
fn elements(t: &mut Track) -> std::collections::BTreeMap<String, CValue> {
    let e = send(t, "project.list_elements@1", obj(&[]));
    assert_eq!(e.outcome, Outcome::Computed, "{e:?}");
    let result = e.result.unwrap();
    items(&result, &["elements"]).iter().map(|e| (text(e, &["id"]), e.clone())).collect()
}

/// A project with two clouds and a circle on each, a mesh between them, one circle undone and another in its
/// place. Its elements, and the one that was undone as it was before.
fn measured(base: &Path) -> (Vec<String>, CValue) {
    let cloud = |t: &mut Track, name: &str, x: f64| {
        let row = |i: u32| {
            let a = f64::from(i) * 0.26;
            CValue::Arr([x + 0.01 * a.cos(), 0.01 * a.sin(), 1e-7 * f64::from(i % 3)].map(CValue::Num).to_vec())
        };
        let points = CValue::Arr((0..24).map(row).collect());
        text(&run(t, "geo.create_point_set@1", &[("name", s(name)), ("points", points)]), &["element"])
    };
    let circle = |t: &mut Track, on: &str, name: &str| {
        text(&run(t, "fit.ls_circle3@1", &[("element", s(on)), ("name", s(name))]), &["element"])
    };
    std::fs::create_dir(base.join("in")).unwrap();
    let mesh = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/io/mesh/tmf/cube_mm.3mf");
    std::fs::copy(mesh, base.join("in/cube.3mf")).unwrap();
    run(&mut session(base, None), "project.create_project@1", &[("target", s("root:work/p")), ("label", s("P"))]);
    let mut t = session(base, Some(("p", OpenMode::Write)));
    let a = cloud(&mut t, "a", 0.0);
    let on_a = circle(&mut t, &a, "on a");
    run(&mut t, "import.mesh_3mf@1", &[("source", s("root:src/cube.3mf"))]);
    let b = cloud(&mut t, "b", 0.1);
    let undone = circle(&mut t, &b, "undone");
    let undone = elements(&mut t).remove(&undone).unwrap();
    run(&mut t, "journal.undo@1", &[]);
    let on_b = circle(&mut t, &b, "on b");
    (vec![a, on_a, b, on_b], undone)
}

/// AC-9 of AUTO.CLI.TARGET.HEADLESS: what names a lost element is missing too, the rest is as it was, and the
/// person is told.
#[test]
fn what_does_not_depend_on_the_damage_can_be_read() {
    let base = temp_dir("damaged-rest");
    let (named, _) = measured(&base);
    let [a, on_a, b, on_b] = &named[..] else { panic!() };
    let lab = Lab { at: commands(&base.join("p")).into_iter().map(|(seq, _)| seq).collect(), base };
    let whole = elements(&mut session(&lab.base, Some(("p", OpenMode::Read))));
    assert_eq!(whole.len(), 5, "{whole:?}");

    // A sound project says nothing.
    let (mut t, said) = rest(&lab.base, "p");
    assert_eq!((elements(&mut t), said.as_str()), (whole.clone(), ""));

    let of_a = lab.at[1];
    lab.changed("cut", |p| cut(&blob(p, of_a, "payload")));
    let refused = send(&mut session(&lab.base, Some(("cut", OpenMode::Read))), "project.list_elements@1", obj(&[]));
    assert!(refused.error.unwrap().message.contains("--damaged"));
    let (mut t, said) = rest(&lab.base, "cut");
    assert!(said.contains(&format!("entry {of_a} (blob/corrupt)")) && said.contains("without 2 entries"), "{said}");
    let left = elements(&mut t);
    let without: Vec<&String> = whole.keys().filter(|id| !left.contains_key(*id)).collect();
    let mut want = [a, on_a];
    want.sort();
    assert_eq!(without, want);
    assert!(left.iter().all(|(id, e)| whole[id] == *e), "{left:?}");
    // The values of what is left are those that were recorded.
    let describe = |t: &mut Track, id: &str| send(t, "project.describe_element@1", obj(&[("id", s(id))]));
    let mut sound = session(&lab.base, Some(("p", OpenMode::Read)));
    for id in [b, on_b] {
        let (was, is) = (describe(&mut sound, id), describe(&mut t, id));
        assert_eq!(is.outcome, Outcome::Computed, "{is:?}");
        assert_eq!(is.result, was.result);
    }
    let lost = describe(&mut t, a).error.unwrap().message;
    assert!(lost.contains(&format!("written by entry {of_a}")), "{lost}");
    // These two read all of the journal.
    for id in ["journal.list_branches@1", "program.list_runs@1"] {
        let failed = send(&mut t, id, obj(&[]));
        let said = failed.error.unwrap_or_else(|| panic!("{id} answered {:?}", failed.result)).message;
        assert!(said.contains("cannot answer for a damaged project, with --damaged either"), "{id}: {said}");
    }
    // The history says all of it, and a list of the whole is not made.
    let checked = send(&mut t, VERIFY, obj(&[])).result.unwrap();
    assert_eq!(damage(&checked), [format!("blob/corrupt@{of_a}")]);
    let replayed = send(&mut t, "journal.replay_verify@1", obj(&[]));
    assert_ne!(replayed.result.map(|r| text_at(&r, &["verdict"])), Some(Some("BIT_IDENTICAL".to_string())));

    // A file that was read is no part of the state: what was recorded from it stands.
    lab.changed("source", |p| std::fs::remove_file(blob(p, lab.at[3], "source")).unwrap());
    assert_eq!(elements(&mut rest(&lab.base, "source").0), whole);
}

const LAST_GONE: &str = "DELETE FROM entries WHERE seq = (SELECT max(seq) FROM entries)";

/// What a write session says of `name`, and what accepting the loss after `last` does.
fn written_and_accepted(base: &Path, name: &str, last: u64) -> (String, Result<Envelope, String>) {
    let refused = new_host(base).open_project(handle(name), OpenMode::Write).map(|()| String::new());
    let mut h = new_host(base);
    h.accepting_a_loss();
    let accepted = h.open_project(handle(name), OpenMode::Write).map_err(|e| e.to_string()).map(|()| {
        let last = obj(&[("last_entry", s(&last.to_string()))]);
        send(&mut tracker(h.into_transport()), "journal.accept_loss@1", last)
    });
    (refused.unwrap_or_else(|e| e.to_string()), accepted)
}

/// REQ-018: only a lost end can be accepted. A person who has other damage as well is told which, and is not sent
/// round in a circle.
#[test]
fn other_damage_is_no_lost_end() {
    let lab = Lab::new("damaged-more");
    let a = lab.at[1];
    let last = rows(&lab.base.join("p"), "SELECT max(seq), '' FROM entries")[0].0;
    let said = |r: Result<Envelope, String>| r.map_or_else(|e| e, |e| e.error.map_or_else(String::new, |e| e.message));

    lab.changed("both", |p| {
        cut(&blob(p, a, "payload"));
        sql(p, LAST_GONE);
    });
    let (refused, accepted) = written_and_accepted(&lab.base, "both", last - 1);
    assert!(
        refused.contains("entries of the project are lost") && refused.contains(&format!("entry {a} is damaged")),
        "{refused}"
    );
    let why = said(accepted);
    assert!(why.contains(&format!("entry {a} (blob/corrupt)")) && !why.contains("accept-loss --last"), "{why}");

    // A checkpoint of another history: nothing is missing at the end.
    lab.changed("fork", |p| {
        let head = format!("sha256:{}", "4".repeat(64));
        let body = format!(
            r#"{{"count":"4","format":"linear-v1","head":"{head}","reason":"close","seq":"4","stream":"record","time":"2026-12-23T00:00:00Z"}}"#
        );
        sql(p, &format!("INSERT INTO checkpoints (stream, entry_hash, body) VALUES ('record', '{head}', CAST('{body}' AS BLOB))"));
    });
    let (refused, accepted) = written_and_accepted(&lab.base, "fork", last);
    assert!(refused.contains("checkpoint/forked_head") && !refused.contains("are lost"), "{refused}");
    assert!(!said(accepted).is_empty());
}

/// The head cache is a copy. A row that is wrong and tells of no lost entry closes nothing, and the next write puts it
/// right (`CORE.JRN.CHAIN.CKPT`, REQ-004 and REQ-006).
#[test]
fn a_wrong_row_of_the_head_cache_closes_no_project() {
    let lab = Lab::new("damaged-cache");
    // The right digest with another type tells of nothing lost either.
    lab.changed("typed", |p| sql(p, "UPDATE heads SET entry_hash = CAST(entry_hash AS BLOB)"));
    run(&mut session(&lab.base, Some(("typed", OpenMode::Write))), "project.create_group@1", &[("name", s("on"))]);
    let typed = rows(&lab.base.join("typed"), "SELECT count(*), 'x' FROM heads WHERE typeof(entry_hash) <> 'text'");
    assert_eq!(typed[0].0, 0);
    let of_main = "FROM entries WHERE branch = 'main' ORDER BY seq DESC LIMIT 1";
    for (name, change) in [
        ("cache", format!("INSERT INTO heads SELECT 'other', hash {of_main}")),
        ("renamed", "UPDATE heads SET branch = 'zz' WHERE branch = 'main'".to_owned()),
        ("empty", "UPDATE heads SET branch = '' WHERE branch = 'main'".to_owned()),
        ("blob", format!("INSERT INTO heads SELECT x'6f', hash {of_main}")),
        ("digest", format!("INSERT INTO heads SELECT 'other', CAST(hash AS BLOB) {of_main}")),
    ] {
        lab.changed(name, |p| sql(p, &change));
        assert_eq!(damage(&verify(&lab.base, name)), ["link/head_branch@"], "{name}");
        elements(&mut session(&lab.base, Some((name, OpenMode::Read))));
        assert_eq!(damage(&verify(&lab.base, name)), ["link/head_branch@"], "a reader changes nothing: {name}");
        run(&mut session(&lab.base, Some((name, OpenMode::Write))), "project.create_group@1", &[("name", s("on"))]);
        // The next writing has put it right.
        assert_eq!(member(&verify(&lab.base, name), &["ok"]), &CValue::Bool(true), "{name}");
    }
}

/// A loss of many entries can be accepted as well as one of few.
#[test]
fn a_long_lost_end_is_accepted() {
    let lab = Lab::new("damaged-long");
    let last = rows(&lab.base.join("p"), "SELECT max(seq), '' FROM entries")[0].0;
    lab.changed("long", |p| {
        let many =
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000) INSERT INTO entry_blobs \
                    SELECT 'sha256:' || printf('%064x', i), 'ref', 'sha256:' || printf('%064x', i) FROM n";
        sql(p, many);
    });
    let (refused, accepted) = written_and_accepted(&lab.base, "long", last);
    assert!(refused.contains(&format!("--last-entry {last}")), "{refused}");
    let done = accepted.unwrap();
    assert_eq!(done.outcome, Outcome::Committed, "{done:?}");
    assert_eq!(text(done.result.as_ref().unwrap(), &["known_lost"]), "3000");
    run(&mut session(&lab.base, Some(("long", OpenMode::Write))), "project.create_group@1", &[("name", s("on"))]);
}

/// `CORE.STO.LAYOUT`, REQ-016: whoever opens a project whose log was lost first is told, also when they only read,
/// for nothing shows it afterwards.
#[test]
fn a_reader_is_told_of_a_lost_log() {
    let lab = Lab::new("damaged-log");
    let mut writer = session(&lab.base, Some(("p", OpenMode::Write)));
    run(&mut writer, "project.create_group@1", &[("name", s("in the log"))]);
    for (name, mode) in [("read", OpenMode::Read), ("write", OpenMode::Write)] {
        let to = lab.base.join(name);
        copy_dir(&lab.base.join("p"), &to);
        std::fs::remove_file(to.join("project.db-wal")).unwrap();
        // The copied lock file names this process, which has the original open.
        let _ = std::fs::remove_file(to.join("lock"));
        let mut h = new_host(&lab.base);
        h.open_project(handle(name), mode).unwrap();
        let said = h.into_transport().take_warnings().join("\n");
        assert!(said.contains("the last changes of this project are lost"), "{name}: {said}");
        // It is said before anybody knows whether the command writes.
        assert!(said.contains("put the file back, but only if nothing has been written"), "{name}: {said}");
    }
    // Also when the first to open it is the catalog of the user, or the command that checks a project.
    for (name, command, key, root) in [
        ("catalog", "stats.register_catalog@1", "project", "root://work/"),
        ("checked", "project.open_project@1", "source", "root:work/"),
    ] {
        let to = lab.base.join(name);
        copy_dir(&lab.base.join("p"), &to);
        std::fs::remove_file(to.join("project.db-wal")).unwrap();
        let _ = std::fs::remove_file(to.join("lock"));
        let mut t = tracker(new_host(&lab.base).with_catalog_settings(lab.base.join("settings")).into_transport());
        let done = send(&mut t, command, obj(&[(key, s(&format!("{root}{name}")))]));
        assert!(matches!(done.outcome, Outcome::Committed | Outcome::Computed), "{name}: {done:?}");
        let said = t.transport().take_warnings().join("\n");
        assert!(said.contains("the last changes of this project are lost"), "{name}: {said}");
    }
}

/// A project that has lost its end is not called sound by the command that checks a project (D-134, 15).
#[test]
fn a_lost_end_is_no_sound_project() {
    let lab = Lab::new("damaged-open");
    lab.changed("end", |p| sql(p, "DELETE FROM entries WHERE seq = (SELECT max(seq) FROM entries)"));
    for (name, sound) in [("p", true), ("end", false)] {
        let mut t = tracker(new_host(&lab.base).into_transport());
        let opened = send(&mut t, "project.open_project@1", obj(&[("source", s(&format!("root:work/{name}")))]));
        assert_eq!(opened.outcome == Outcome::Computed, sound, "{name}: {opened:?}");
        if !sound {
            let said = opened.error.unwrap().message;
            assert!(
                said.contains("the last entries of the project are lost") && said.contains("accept-loss"),
                "{said}"
            );
        }
    }
}

type Change<'a> = (&'static str, Box<dyn Fn(&Path) + 'a>);

/// Whatever is damaged, what is shown is a part of what was there, with the values that were recorded.
#[test]
fn what_is_left_is_always_a_part_of_what_was_there() {
    let base = temp_dir("damaged-part");
    let (_, undone) = measured(&base);
    let lab = Lab { at: Vec::new(), base };
    let whole = elements(&mut session(&lab.base, Some(("p", OpenMode::Read))));
    let last = rows(&lab.base.join("p"), "SELECT max(seq), '' FROM entries")[0].0;
    let (mut read, mut refused) = (0, 0);
    for seq in 1..=last {
        let changes: [Change<'_>; 3] = [
            ("cut", Box::new(|p: &Path| cut(&blob(p, seq, "payload")))),
            ("head", Box::new(|p: &Path| break_header(p, seq))),
            ("row", Box::new(|p: &Path| sql(p, &format!("DELETE FROM entries WHERE seq = {seq}")))),
        ];
        for (what, change) in changes {
            let name = format!("{what}{seq}");
            let root = lab.changed(&name, change);
            let mut h = new_host(&lab.base);
            h.reading_the_rest();
            h.open_project(handle(&name), OpenMode::Read).unwrap();
            let transport = h.into_transport();
            let said = transport.take_warnings().join("\n");
            let mut t = tracker(transport);
            let e = send(&mut t, "project.list_elements@1", obj(&[]));
            let Some(result) = e.result else {
                assert!(e.error.unwrap().message.contains("damaged"), "{name}");
                refused += 1;
                continue;
            };
            read += 1;
            let left = items(&result, &["elements"]);
            // If the header of an entry is lost, the state is the one before it, also before the undo.
            let known = |e: &CValue| whole.get(&text(e, &["id"])) == Some(e) || (what != "cut" && *e == undone);
            assert!(left.iter().all(known), "{name}: {left:?}");
            assert!(said.contains("damaged"), "{name}: {said:?} {left:?}");
            drop(t);
            std::fs::remove_dir_all(root).unwrap();
        }
    }
    println!("{read} read and {refused} refused of {} entries", last);
    assert!(read > refused, "{read} read, {refused} refused");
}

/// A name that is in another list than the one that a warning gives is not enough: this is the case that must
/// not pass as normal. An element that a lost entry changed is shown as it was, and the warning names it.
#[test]
fn an_element_whose_last_change_is_lost_is_named_as_old() {
    let base = temp_dir("damaged-old");
    let (named, _) = measured(&base);
    let mut t = session(&base, Some(("p", OpenMode::Write)));
    run(&mut t, "project.rename_element@1", &[("id", s(&named[0])), ("name", s("renamed"))]);
    drop(t);
    let lab = Lab { at: commands(&base.join("p")).into_iter().map(|(seq, _)| seq).collect(), base };
    let last = *lab.at.last().unwrap();
    let no_row = format!(
        "DELETE FROM entry_blobs WHERE role = 'payload' AND entry_hash = (SELECT hash FROM entries WHERE seq = {last})"
    );
    let changes: [Change<'_>; 3] = [
        ("cut", Box::new(|p: &Path| cut(&blob(p, last, "payload")))),
        ("no_row", Box::new(|p: &Path| sql(p, &no_row))),
        ("kind", Box::new(|p: &Path| sql(p, &format!("UPDATE entries SET kind = 'event' WHERE seq = {last}")))),
    ];
    for (name, change) in changes {
        lab.changed(name, change);
        let refused = send(&mut session(&lab.base, Some((name, OpenMode::Read))), "project.list_elements@1", obj(&[]));
        assert_eq!(refused.outcome, Outcome::Failed, "{name}: the old name is shown as if it were the present one");
        let (mut t, said) = rest(&lab.base, name);
        assert_eq!(elements(&mut t).len(), 5, "{name}");
        assert!(said.contains("shown as they were before") && said.contains(&named[0]), "{name}: {said}");
    }
}

/// Two entries that delete say the same of what they deleted. That is no reason to call one a dependant.
#[test]
fn a_deletion_does_not_depend_on_another_one() {
    let base = temp_dir("damaged-deleted");
    measured(&base);
    let mut t = session(&base, Some(("p", OpenMode::Write)));
    let mut layer = |name: &str| {
        run(&mut t, "geo.create_layer@1", &[("name", s(name))]);
        let query = "SELECT seq, json_extract(CAST(header AS TEXT), '$.command.outputs[0].entity') FROM entries \
                     WHERE kind = 'command' ORDER BY seq";
        rows(&base.join("p"), query).pop().unwrap().1
    };
    let layers = [layer("LA"), layer("LB")];
    for id in &layers {
        run(&mut t, "geo.delete_layer@1", &[("layer", s(id))]);
    }
    // More than the entries that are looked for one by one.
    for i in 0..21 {
        run(&mut t, "geo.create_layer@1", &[("name", s(&format!("L{i}")))]);
    }
    drop(t);
    let lab = Lab { at: commands(&base.join("p")).into_iter().map(|(seq, _)| seq).collect(), base };
    let first = lab.at[lab.at.len() - 23];
    lab.changed("cut", |p| cut(&blob(p, first, "payload")));
    let v = verify(&lab.base, "cut");
    assert_eq!(damage(&v), [format!("blob/corrupt@{first}")]);
    assert_eq!(numbers(&v, &["damage", "dependants", "first"]), Vec::<u64>::new());
    let (_, said) = rest(&lab.base, "cut");
    // Each change of the layers holds the digest of all of them, so none after the lost one can be applied, and
    // the person is told of both layers that are there again.
    assert!(said.contains("without 23 entries") && layers.iter().all(|id| said.contains(id)), "{said}");
}

/// The whole row of an entry is something else, so nobody knows its branch: everything after it may depend on
/// it, and every entry that is not applied is counted.
#[test]
fn an_entry_that_is_overwritten_leaves_everything_after_it_in_doubt() {
    let lab = Lab::new("damaged-overwritten");
    let (a, last) = (lab.at[1], *lab.at.last().unwrap());
    let other = format!("sha256:{}", "7".repeat(64));
    lab.changed("row", |p| {
        sql(
            p,
            &format!(
                "UPDATE entries SET header = x'7b7d', hash = '{other}', prev_hash = '{other}', branch = 'zz' WHERE seq = {a}"
            ),
        );
    });
    let v = verify(&lab.base, "row");
    assert_eq!(numbers(&v, &["damage", "dependants", "first"]), ((a + 2)..=last).collect::<Vec<_>>());
    // The entry after it names one that is not there.
    assert_eq!(damage(&v)[1], format!("link/broken@{}", a + 1));
    let (_, said) = rest(&lab.base, "row");
    assert!(said.contains(&format!("without {} entries", last - a + 1)) && said.contains("saved copy"), "{said}");
}

/// A saved copy whose own first entry is lost must not pass as the project that it was copied from.
#[test]
fn a_copy_without_its_identity_is_not_the_original() {
    let base = temp_dir("damaged-copy");
    measured(&base);
    let mut t = session(&base, Some(("p", OpenMode::Write)));
    run(&mut t, "project.save_project_as@1", &[("target", s("root:work/q")), ("label", s("Copy"))]);
    drop(t);
    run(&mut session(&base, Some(("q", OpenMode::Write))), "project.create_group@1", &[("name", s("later"))]);
    let of = commands(&base.join("q"));
    let own = of.iter().rev().find(|(_, id)| id == "project.save_project_as").unwrap().0;
    let changes: [Change<'_>; 4] = [
        ("header", Box::new(|q: &Path| break_header(q, own))),
        ("payload", Box::new(|q: &Path| cut(&blob(q, own, "payload")))),
        ("session", Box::new(|q: &Path| break_header(q, own - 1))),
        ("gone", Box::new(|q: &Path| sql(q, &format!("DELETE FROM entries WHERE seq = {own}")))),
    ];
    for (name, change) in changes {
        let to = base.join(name);
        assert!(std::process::Command::new("cp").arg("-r").args([&base.join("q"), &to]).status().unwrap().success());
        change(&to);
        let (mut t, said) = rest(&base, name);
        let e = send(&mut t, "project.list_elements@1", obj(&[]));
        if name == "gone" {
            // Nothing tells what was there.
            assert!(said.contains("saved copy"), "{said}");
        } else {
            let why = e.error.unwrap_or_else(|| panic!("{name}: {said}")).message;
            assert!(why.contains("the entry that made the project is damaged"), "{name}: {why}");
        }
    }
}

/// With several rows of payloads gone after an undo, and with a lost end, what is left is still shown.
#[test]
fn several_losses_after_an_undo_and_a_lost_end_are_told() {
    let base = temp_dir("damaged-several");
    let (named, _) = measured(&base);
    let lab = Lab { at: commands(&base.join("p")).into_iter().map(|(seq, _)| seq).collect(), base };
    lab.changed("rows", |p| {
        for seq in [lab.at[1], lab.at[4]] {
            sql(
                p,
                &format!(
                    "DELETE FROM entry_blobs WHERE role = 'payload' AND entry_hash = (SELECT hash FROM entries WHERE seq = {seq})"
                ),
            );
        }
    });
    let (mut t, said) = rest(&lab.base, "rows");
    let left = elements(&mut t);
    assert_eq!(left.len(), 1, "{said} {left:?}");
    assert!(named.iter().all(|id| !left.contains_key(id)));
    lab.changed("end", |p| sql(p, "DELETE FROM entries WHERE seq = (SELECT max(seq) FROM entries)"));
    let (mut t, said) = rest(&lab.base, "end");
    assert!(said.contains("truncated") || said.contains("head_past_chain"), "{said}");
    assert_eq!(elements(&mut t).len(), 4);
}

/// D-134, 14 to 17: a project whose last entries are lost is not written to, however often somebody tries, until
/// they accept the loss. That is an entry, and the verification goes on naming what is lost.
#[test]
fn somebody_goes_on_without_the_lost_entries() {
    let base = temp_dir("damaged-end");
    measured(&base);
    let lab = Lab { at: Vec::new(), base };
    let last = rows(&lab.base.join("p"), "SELECT max(seq), '' FROM entries")[0].0;
    let cases = [
        ("one", last - 1, "DELETE FROM entries WHERE seq = (SELECT max(seq) FROM entries)".to_string()),
        ("three", last - 3, format!("DELETE FROM entries WHERE seq > {}", last - 3)),
        // Only a head still names it.
        (
            "head",
            last - 1,
            "DELETE FROM checkpoints; DELETE FROM entry_blobs WHERE entry_hash = (SELECT hash FROM entries ORDER BY \
             seq DESC LIMIT 1); DELETE FROM entries WHERE seq = (SELECT max(seq) FROM entries)"
                .to_string(),
        ),
    ];
    for (name, end, change) in &cases {
        let root = lab.changed(name, |p| sql(p, change));
        for _ in 0..3 {
            let refused = new_host(&lab.base).open_project(handle(name), OpenMode::Write).unwrap_err().to_string();
            assert!(refused.contains(&format!("the journal ends at entry {end}")), "{name}: {refused}");
            assert!(refused.contains(&format!("fid journal accept-loss --last-entry {end}")), "{name}: {refused}");
        }
        let accept = |last: u64| {
            let mut h = new_host(&lab.base);
            h.accepting_a_loss();
            h.open_project(handle(name), OpenMode::Write).unwrap();
            send(
                &mut tracker(h.into_transport()),
                "journal.accept_loss@1",
                obj(&[("last_entry", s(&last.to_string()))]),
            )
        };
        assert_eq!(accept(end + 1).outcome, Outcome::Failed, "{name}: another loss than the one that was told");
        let done = accept(*end);
        assert_eq!(done.outcome, Outcome::Committed, "{name}: {done:?}");
        assert_eq!(text(done.result.as_ref().unwrap(), &["last_entry"]), end.to_string());

        // Work goes on, and reading needs no flag any more.
        run(&mut session(&lab.base, Some((name, OpenMode::Write))), "project.create_group@1", &[("name", s("on"))]);
        elements(&mut session(&lab.base, Some((name, OpenMode::Read))));
        let v = verify(&lab.base, name);
        let by = numbers(&v, &["damage", "accepted", "first"]);
        let entry = commands(&root).into_iter().find(|(_, id)| id == "journal.accept_loss").unwrap().0;
        assert_eq!((member(&v, &["ok"]), by), (&CValue::Bool(false), vec![entry]), "{name}: {v:?}");
        if *name == "head" {
            // The head of the branch is the new one now, so the entry alone tells of the loss.
            assert_eq!(damage(&v), vec![format!("link/lost_end@{entry}")]);
            continue;
        }
        // Another loss is another one.
        sql(&root, "DELETE FROM entries WHERE seq = (SELECT max(seq) FROM entries)");
        assert!(new_host(&lab.base).open_project(handle(name), OpenMode::Write).is_err(), "{name}");
        let now = rows(&root, "SELECT max(seq), '' FROM entries")[0].0;
        assert_eq!(accept(now + 1).outcome, Outcome::Failed, "{name}: that entry is gone");
        assert_eq!(accept(now).outcome, Outcome::Committed, "{name}");
    }
    // A sound project has nothing to accept, and one with other damage does not open this way.
    let mut h = new_host(&lab.base);
    h.accepting_a_loss();
    h.open_project(handle("p"), OpenMode::Write).unwrap();
    let e = send(&mut tracker(h.into_transport()), "journal.accept_loss@1", obj(&[("last_entry", s("1"))]));
    assert_eq!(e.outcome, Outcome::Failed);
    lab.changed("both", |p| {
        sql(p, &cases[0].2);
        sql(p, "UPDATE entries SET branch = 'x' WHERE seq = 4");
    });
    let mut h = new_host(&lab.base);
    h.accepting_a_loss();
    assert!(h.open_project(handle("both"), OpenMode::Write).is_err());
}

/// D-134, 15: a head that names an entry which is not there can be all that tells of a lost one. Whatever somebody
/// tries, on whichever branch the row is, it stays until the loss is accepted, and then an entry holds it.
#[test]
fn the_trace_of_a_lost_entry_survives_every_writing() {
    let lab = Lab::new("damaged-trace");
    let agent = |name: &str, mode: OpenMode| {
        let row = obj(&[("id", s("work")), ("kind", s("export")), ("path", s(lab.base.to_str().unwrap()))]);
        let roots = Roots::from_value(&CValue::Arr(vec![row])).unwrap();
        let mut h =
            InProcessHost::with_agent(plain_host(), "Claude", roots, Composition::workspace().unwrap()).unwrap();
        h.open_project(handle(name), mode).map(|()| tracker(h.into_transport()))
    };
    let mut t = agent("p", OpenMode::Write).unwrap();
    run(&mut t, "project.create_group@1", &[("name", s("of the agent"))]);
    drop(t);
    let mut t = session(&lab.base, Some(("p", OpenMode::Write)));
    let from =
        rows(&lab.base.join("p"), "SELECT seq, hash FROM entries WHERE branch = 'main' ORDER BY seq DESC LIMIT 1");
    run(&mut t, "journal.create_branch@1", &[("name", s("trial/a")), ("from", s(&from[0].1))]);
    drop(t);
    let lost = format!("sha256:{}", "7".repeat(64));
    // With entries, of an agent, without entries, and one that the project does not know.
    for (name, branch) in [("main", "main"), ("agent", "agent/claude/1"), ("new", "trial/a"), ("other", "gone/x")] {
        let root = lab.changed(name, |p| {
            sql(p, &format!("DELETE FROM heads WHERE branch = '{branch}'"));
            sql(p, &format!("INSERT INTO heads VALUES ('{branch}', '{lost}')"));
        });
        let kept = |after: &str| {
            let query = format!("SELECT 1, entry_hash FROM heads WHERE branch = '{branch}'");
            assert_eq!(rows(&root, &query), [(1, lost.clone())], "{name}: gone after {after}");
        };
        // A stray row beside it brings the deletion of those on.
        sql(&root, "INSERT INTO heads SELECT 'stray', hash FROM entries WHERE seq = 2");
        let last = rows(&root, "SELECT max(seq), '' FROM entries")[0].0;
        for _ in 0..2 {
            assert!(new_host(&lab.base).open_project(handle(name), OpenMode::Write).is_err(), "{name}");
            kept("an opening for writing");
            assert!(agent(name, OpenMode::Write).is_err(), "{name}");
            kept("an opening of an agent");
            assert!(new_host(&lab.base).open_project(handle(name), OpenMode::Read).is_err(), "{name}");
            kept("an opening for reading");
            let opened = [("source", s(&format!("root:work/{name}")))];
            let mut free = tracker(new_host(&lab.base).into_transport());
            assert_eq!(send(&mut free, "project.open_project@1", obj(&opened)).outcome, Outcome::Failed, "{name}");
            kept("project.open_project");
            let catalog = new_host(&lab.base).with_catalog_settings(lab.base.join("settings"));
            let project = [("project", s(&format!("root://work/{name}")))];
            send(&mut tracker(catalog.into_transport()), "stats.register_catalog@1", obj(&project));
            kept("the catalog");
            // What an agent and the command line do with a damaged project.
            let mut read = session(&lab.base, Some((name, OpenMode::Read)));
            for command in ["project.create_group@1", "journal.undo@1", "project.close_project@1"] {
                send(&mut read, command, obj(&[("name", s("x"))]));
            }
            drop(read);
            kept("commands on a project open for reading");
            let (mut left, _) = rest(&lab.base, name);
            elements(&mut left);
            drop(left);
            kept("reading what is left");
            // The only command that opens it for writing, with another loss than the one there is.
            let mut h = new_host(&lab.base);
            h.accepting_a_loss();
            h.open_project(handle(name), OpenMode::Write).unwrap();
            let mut t = tracker(h.into_transport());
            let other = obj(&[("last_entry", s(&(last + 1).to_string()))]);
            assert_eq!(send(&mut t, "journal.accept_loss@1", other).outcome, Outcome::Failed, "{name}");
            for command in ["project.create_group@1", "journal.undo@1", "project.close_project@1"] {
                let params = if command.contains("group") { obj(&[("name", s("x"))]) } else { obj(&[]) };
                let done = send(&mut t, command, params);
                assert_ne!(done.outcome, Outcome::Committed, "{name}: {command} covers the loss");
            }
            drop(t);
            kept("a session that accepts a loss");
        }
        // A confirmation is an entry too.
        let mut h = host(confirming_host(), PortKind::Cli, roots("work", "export", &lab.base));
        h.confirm_human().unwrap();
        h.accepting_a_loss();
        assert!(h.open_project(handle(name), OpenMode::Write).is_err(), "{name}");
        kept("a confirmation");
        let mut h = new_host(&lab.base);
        h.accepting_a_loss();
        h.open_project(handle(name), OpenMode::Write).unwrap();
        let mut t = tracker(h.into_transport());
        run(&mut t, "journal.accept_loss@1", &[("last_entry", s(&last.to_string()))]);
        drop(t);
        // The entry that accepts the loss holds what the row said.
        run(&mut session(&lab.base, Some((name, OpenMode::Write))), "project.create_group@1", &[("name", s("on"))]);
        let v = verify(&lab.base, name);
        assert_eq!(numbers(&v, &["damage", "accepted", "first"]).len(), 1, "{name}: {v:?}");
    }
}
