//! What a damaged project still tells (D-134, part 2; spec node CORE.JRN.CHAIN.VERIFY, AC-10 to AC-12). The
//! project is made with commands and then changed behind the program's back, one thing at a time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{InProcessHost, ProjectRef};
use fid_store::schema::open_write;
use fid_store::{OpenMode, ProjectLocation, Store};
use fid_surface::Outcome;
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
        assert!(damage(&v).contains(first), "{name}: {:?}", damage(&v));
        let failure = member(&v, &["failure"]);
        assert!(items(&v, &["damage", "first"]).contains(failure), "{name}: {failure:?} is not in {:?}", damage(&v));
        if *name == "tail" {
            continue; // Its state can be read (D-134, part 4 refuses to write).
        }
        let read = |command: &str, params: &[(&str, CValue)]| {
            send(&mut session(&lab.base, Some((name, OpenMode::Read))), command, obj(params))
        };
        if ["stream", "header", "last_header", "row_gone", "payload_cut", "genesis_cut", "session_cut"].contains(name) {
            let refused = read("project.list_elements@1", &[]);
            let said = refused.error.as_ref().unwrap_or_else(|| panic!("{name}: {refused:?}")).message.clone();
            assert!(
                said.contains("the project is damaged") && said.contains("fid journal verify-chain"),
                "{name}: {said}"
            );
        }
        // Without the project the program still calculates.
        assert_eq!(read("journal.list_entries@1", &[("to_seq", s("1"))]).outcome, Outcome::Computed, "{name}");
        let written = new_host(&lab.base).open_project(handle(name), OpenMode::Write);
        assert!(written.is_err(), "{name} opened for writing");
        assert_eq!(content(&root), before, "{name}");
    }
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
