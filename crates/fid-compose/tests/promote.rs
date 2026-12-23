//! CORE.JRN.BR.PROMO on real projects: a person, an agent or a script adopts what an agent did on
//! its own branch, and no other entry of an agent gets there.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::{digest, CValue};
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::path::Path;

const PROMOTE: &str = "journal.promote_branch@1";
const PROTECTED: &str = "journal.promote_protected_branch@1";
const REQUEST: &str = "journal.request_promote_branch@1";
const BRANCH: &str = "agent/claude/1";

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn on(mut host: InProcessHost, mode: OpenMode) -> Track {
    host.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    tracker(host.into_transport())
}

fn agent(base: &Path) -> Track {
    let roots = roots("work", "export", base);
    on(
        InProcessHost::with_agent(plain_host(), "Claude", roots, Composition::workspace().unwrap()).unwrap(),
        OpenMode::Write,
    )
}

fn script(base: &Path, mode: OpenMode) -> Track {
    on(host(plain_host(), PortKind::Cli, roots("work", "export", base)), mode)
}

fn person(base: &Path) -> Track {
    let mut person = host(confirming_host(), PortKind::Cli, roots("work", "export", base));
    person.confirm_human().unwrap();
    on(person, OpenMode::Write)
}

fn committed(e: Envelope) -> CValue {
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    e.result.unwrap_or(CValue::Null)
}

fn group(t: &mut Track, name: &str) -> String {
    let made = committed(send(t, "project.create_group@1", obj(&[("name", s(name))])));
    text_at(&made, &["group"]).unwrap()
}

fn rename(t: &mut Track, id: &str) -> Outcome {
    send(t, "project.rename_element@1", obj(&[("id", s(id)), ("name", s("renamed"))])).outcome
}

/// The parameters of a promotion of `source` into main, bound to the diff as it is now.
fn binding(t: &mut Track, source: &str) -> CValue {
    let diff = send(t, "journal.diff_branch@1", obj(&[("source", s(source)), ("target", s("main"))]));
    assert_eq!(diff.outcome, Outcome::Computed, "{diff:?}");
    let diff = diff.result.unwrap();
    let head = |side: &str| text_at(&diff, &[side, "head"]).map_or(CValue::Null, |h| s(&h));
    obj(&[
        ("source", s(source)),
        ("target", s("main")),
        ("source_head", head("source")),
        ("target_head", head("target")),
        ("diff", s(&digest(&diff).unwrap().to_string())),
    ])
}

fn with(params: &CValue, key: &str, value: CValue) -> CValue {
    let CValue::Obj(mut o) = params.clone() else { panic!() };
    o.insert(key.to_string(), value);
    CValue::Obj(o)
}

fn reason(e: &Envelope) -> String {
    assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
    detail(e, "bus_reason").unwrap()
}

/// A project with a group on main, and one that an agent made on its branch.
fn proposal(base: &Path) -> (String, String) {
    new_project(base);
    let shared = group(&mut script(base, OpenMode::Write), "shared");
    let mut t = agent(base);
    let own = group(&mut t, "own");
    assert_eq!(rename(&mut t, &shared), Outcome::Committed);
    (shared, own)
}

/// AC-1: after a fast-forward main has what the agent did, in the session of the person, in a later
/// one and in one that was reading all the time. The entries of the agent are not written again.
#[test]
fn ac1_a_person_adopts_the_work_of_an_agent() {
    let base = temp_dir("promote");
    let (_, own) = proposal(&base);
    let dir = base.join("p");
    let mut reader = script(&base, OpenMode::Read);
    let groups = |t: &mut Track| {
        let list = send(t, "project.list_elements@1", obj(&[]));
        assert_eq!(list.outcome, Outcome::Computed, "{list:?}");
    };
    groups(&mut reader);
    let mut t = person(&base);
    assert_eq!(rename(&mut t, &own), Outcome::Failed);
    let params = binding(&mut t, BRANCH);
    let before = journal_headers(&dir).len();
    let result = committed(send(&mut t, PROMOTE, params.clone()));
    assert_eq!(text_at(&result, &["promotion", "mode"]).as_deref(), Some("fast_forward"));

    let headers = journal_headers(&dir);
    assert_eq!(headers.len(), before + 1, "nothing ran again");
    let entry = headers.last().unwrap();
    assert_eq!(text_at(entry, &["branch"]).as_deref(), Some("main"));
    assert_eq!(text_at(entry, &["principal", "kind"]).as_deref(), Some("human"));
    assert_eq!(text_at(entry, &["logical_parent"]), text_at(&params, &["source_head"]));
    assert_eq!(rename(&mut t, &own), Outcome::Committed);
    // The same promotion cannot be made twice, and there is nothing left to promote.
    assert_eq!(reason(&send(&mut t, PROMOTE, params)), "expected_head_mismatch");
    drop(t);

    groups(&mut reader);
    drop(reader);
    let mut later = script(&base, OpenMode::Write);
    assert_eq!(rename(&mut later, &own), Outcome::Committed);
    let checked = send(&mut later, "journal.verify_chain@1", obj(&[]));
    assert_eq!(checked.outcome, Outcome::Computed, "{checked:?}");
    drop(later);
    // The next agent session starts from main with all of that.
    assert_eq!(rename(&mut agent(&base), &own), Outcome::Committed);
}

fn on_main(dir: &Path) -> Vec<CValue> {
    journal_headers(dir).into_iter().filter(|h| text_at(h, &["branch"]).as_deref() == Some("main")).collect()
}

/// AC-5: an agent adopts its own work into main and goes on working in the same session, again and
/// again. The entries on main name the agent, and nothing else of it is written there.
#[test]
fn ac5_an_agent_promotes_its_own_work_again_and_again() {
    let base = temp_dir("promote-agent");
    new_project(&base);
    let shared = group(&mut script(&base, OpenMode::Write), "shared");
    let dir = base.join("p");
    let before = on_main(&dir).len();
    let mut t = agent(&base);
    let mut made = Vec::new();
    for n in 1..=3 {
        let source = format!("agent/claude/{n}");
        made.push(group(&mut t, &format!("round {n}")));
        // The later rounds build on what the earlier ones brought into main.
        for id in &made {
            assert_eq!(rename(&mut t, id), Outcome::Committed, "round {n}");
        }
        let params = binding(&mut t, &source);
        let result = committed(send(&mut t, PROMOTE, params));
        assert_eq!(text_at(&result, &["promotion", "source"]), Some(source));
        // The list of proposals has the work as adopted, and there is nothing to undo on a branch that is new.
        let listed = send(&mut t, "view.list_proposals@1", obj(&[]));
        assert_eq!(listed.outcome, Outcome::Computed, "{listed:?}");
        assert_eq!(reason(&send(&mut t, "journal.undo@1", obj(&[]))), "false");
        assert_eq!(reason(&send(&mut t, "journal.undo@1", obj(&[("branch", s("main"))]))), "false");
    }
    assert_eq!(rename(&mut t, &shared), Outcome::Committed);
    drop(t);
    let main = on_main(&dir);
    assert_eq!(main.len(), before + 3, "only the promotions");
    for entry in &main[before..] {
        assert_eq!(text_at(entry, &["command", "id"]).as_deref(), Some("journal.promote_branch"), "{entry:?}");
        assert_eq!(text_at(entry, &["principal", "kind"]).as_deref(), Some("agent"));
    }
    // Everybody else has it, in a new process, and the journal is whole.
    let mut later = script(&base, OpenMode::Write);
    for id in &made {
        assert_eq!(rename(&mut later, id), Outcome::Committed);
    }
    assert_eq!(send(&mut later, "journal.verify_chain@1", obj(&[])).outcome, Outcome::Computed);
    assert_eq!(send(&mut later, "view.list_proposals@1", obj(&[])).outcome, Outcome::Computed);
}

/// AC-4: an agent protects main and brings work into it afterwards. A script does the same.
#[test]
fn ac4_a_protected_branch_takes_the_protected_promotion_of_an_agent() {
    let base = temp_dir("promote-protected");
    let (_, own) = proposal(&base);
    let mut t = agent(&base);
    committed(send(&mut t, "journal.protect_branch@1", obj(&[("branch", s("main"))])));
    let now = binding(&mut t, BRANCH);
    assert_eq!(reason(&send(&mut t, PROMOTE, now.clone())), "target_protected");
    // Nobody can confirm anything yet, so a call that claims a confirmation is refused.
    assert_eq!(reason(&send(&mut t, PROTECTED, with(&now, "assertion", s("me")))), "capability_missing");
    let result = committed(send(&mut t, PROTECTED, now));
    assert_eq!(text_at(&result, &["promotion", "assertion"]), None, "nobody confirmed it");
    drop(t);
    let mut t = script(&base, OpenMode::Write);
    assert_eq!(rename(&mut t, &own), Outcome::Committed);
    drop(t);
    group(&mut agent(&base), "second");
    let mut t = script(&base, OpenMode::Write);
    let last = binding(&mut t, "agent/claude/3");
    committed(send(&mut t, PROTECTED, last));
}

/// The way into main is the promotion and nothing else: what an agent does otherwise stays on its
/// branch, and a refused promotion leaves no trace. A request moves nothing.
#[test]
fn nothing_else_of_an_agent_reaches_main() {
    let base = temp_dir("promote-gate");
    let (_, own) = proposal(&base);
    let dir = base.join("p");
    let before = on_main(&dir);
    let mut t = agent(&base);
    let first = binding(&mut t, BRANCH);
    // This session has a branch of its own, so it cannot leave a request on the other one.
    assert_eq!(reason(&send(&mut t, REQUEST, first.clone())), "false");
    let more = group(&mut t, "more");
    let mine = binding(&mut t, "agent/claude/2");
    let asked = committed(send(&mut t, REQUEST, with(&mine, "note", s("please adopt this"))));
    assert_eq!(text_at(&asked, &["request", "source"]).as_deref(), Some("agent/claude/2"));
    let current = binding(&mut t, "agent/claude/2");
    // Claims in the parameters are no parameters, and a promotion goes to the open branch only.
    for wrong in [
        with(&current, "principal", s("human:root")),
        with(&current, "target", s("nope")),
        with(&current, "target", s(BRANCH)),
        with(&current, "target", s("agent/claude/2")),
    ] {
        assert_eq!(send(&mut t, PROMOTE, wrong.clone()).outcome, Outcome::Failed, "{wrong:?}");
    }
    let made = committed(send(
        &mut t,
        "journal.create_branch@1",
        obj(&[("name", s("trial/a")), ("from", s(&text_at(&current, &["target_head"]).unwrap()))]),
    ));
    assert_eq!(text_at(&made, &["branch", "owner"]).as_deref(), Some("human"));
    let current = binding(&mut t, "agent/claude/2");
    assert_eq!(reason(&send(&mut t, PROMOTE, with(&current, "target", s("trial/a")))), "expected_digest_mismatch");
    // Refused promotions do not take the branch of the session away.
    assert_eq!(rename(&mut t, &more), Outcome::Committed);
    assert_eq!(on_main(&dir), before);
    drop(t);
    let mut t = script(&base, OpenMode::Write);
    assert_eq!((rename(&mut t, &own), rename(&mut t, &more)), (Outcome::Failed, Outcome::Failed));
}

/// REQ-006 and the bindings: what was not approved does not land, and what would need the steps to
/// run again is refused as long as nothing can do that.
#[test]
fn a_promotion_is_bound_to_what_was_approved() {
    let base = temp_dir("promote-bound");
    let (shared, own) = proposal(&base);
    let mut t = person(&base);
    let good = binding(&mut t, BRANCH);
    let zero = s(&format!("sha256:{}", "0".repeat(64)));
    assert_eq!(reason(&send(&mut t, PROMOTE, with(&good, "diff", zero.clone()))), "expected_digest_mismatch");
    assert_eq!(reason(&send(&mut t, PROMOTE, with(&good, "source_head", zero))), "expected_head_mismatch");
    assert_eq!(reason(&send(&mut t, PROMOTE, with(&good, "target", s(BRANCH)))), "false");
    let back = with(&with(&good, "source", s("main")), "target", s(BRANCH));
    assert_eq!(reason(&send(&mut t, PROMOTE, back)), "false", "into an agent branch");
    // main moves on: the diff is another one, and it is no fast-forward any more.
    assert_eq!(rename(&mut t, &shared), Outcome::Committed);
    assert_eq!(reason(&send(&mut t, PROMOTE, good)), "expected_head_mismatch");
    let forked = binding(&mut t, BRANCH);
    assert_eq!(reason(&send(&mut t, PROMOTE, forked)), "capability_missing");
    assert_eq!(rename(&mut t, &own), Outcome::Failed);
    // A protected main takes no plain promotion, and the protected one needs the same head.
    committed(send(&mut t, "journal.protect_branch@1", obj(&[("branch", s("main"))])));
    let now = binding(&mut t, BRANCH);
    assert_eq!(reason(&send(&mut t, PROMOTE, now.clone())), "target_protected");
    assert_eq!(reason(&send(&mut t, PROTECTED, now)), "capability_missing");
}

fn state_of(t: &mut Track, branch: &str) -> String {
    let listed = send(t, "view.list_proposals@1", obj(&[("include_closed", CValue::Bool(true))]));
    let Some(CValue::Arr(rows)) = &listed.result else { panic!("{listed:?}") };
    let row = rows.iter().find(|r| text_at(r, &["branch"]).as_deref() == Some(branch));
    row.map_or_else(|| "none".into(), |r| text_at(r, &["state"]).unwrap())
}

fn moves(t: &mut Track, command: &str) -> (String, String) {
    let moved = committed(send(t, command, obj(&[])));
    (text_at(&moved, &["from"]).unwrap(), text_at(&moved, &["to"]).unwrap())
}

/// AC-6: one undo takes a whole promotion back, also with a request inside the branch, and one redo brings it again.
/// The proposal is open in between, and everybody sees the same, also in a later process.
#[test]
fn ac6_a_promotion_is_undone_and_done_again_in_one_step() {
    let base = temp_dir("promote-undo");
    new_project(&base);
    let shared = group(&mut script(&base, OpenMode::Write), "shared");
    let mut t = agent(&base);
    let first = group(&mut t, "first");
    let filed = send(
        &mut t,
        FILE_REQUEST,
        asked("migrate.adopt_form_map@1", obj(&[("template", s("t")), ("expected_digest", s("x"))])),
    );
    assert_eq!(filed.outcome, Outcome::RequestFiled, "{filed:?}");
    let second = group(&mut t, "second");
    drop(t);

    let mut t = script(&base, OpenMode::Write);
    let params = binding(&mut t, BRANCH);
    committed(send(&mut t, PROMOTE, params.clone()));
    assert_eq!(state_of(&mut t, BRANCH), "applied");
    let entry = text_at(on_main(&base.join("p")).last().unwrap(), &["hash"]).unwrap();
    let before = text_at(&params, &["target_head"]).unwrap();

    assert_eq!(moves(&mut t, "journal.undo@1"), (entry.clone(), before.clone()));
    assert_eq!((rename(&mut t, &first), rename(&mut t, &second)), (Outcome::Failed, Outcome::Failed));
    assert_eq!(state_of(&mut t, BRANCH), "open");
    drop(t);
    let mut t = script(&base, OpenMode::Write);
    assert_eq!(rename(&mut t, &first), Outcome::Failed);
    assert_eq!(moves(&mut t, "journal.redo@1"), (before.clone(), entry.clone()));
    assert_eq!(state_of(&mut t, BRANCH), "applied");
    drop(t);
    let mut t = script(&base, OpenMode::Write);
    for id in [&shared, &first, &second] {
        assert_eq!(rename(&mut t, id), Outcome::Committed);
    }
    // Three renames and the promotion, in one step each.
    for _ in 0..3 {
        moves(&mut t, "journal.undo@1");
    }
    assert_eq!(moves(&mut t, "journal.undo@1"), (entry, before));
    // What was taken back can be adopted anew, for main is where it was.
    let listed = send(&mut t, "view.list_proposals@1", obj(&[]));
    let Some(CValue::Arr(rows)) = &listed.result else { panic!("{listed:?}") };
    assert!(matches!(&rows[..], [CValue::Obj(row)] if row["stale"] == CValue::Bool(false)), "{rows:?}");
    let again = binding(&mut t, BRANCH);
    committed(send(&mut t, PROMOTE, again));
    assert_eq!(rename(&mut t, &second), Outcome::Committed);
    assert_eq!(send(&mut t, "journal.verify_chain@1", obj(&[])).outcome, Outcome::Computed);
}

/// D-072: the rejection of an agent stands on its own branch and counts all the same, for its own work and for
/// that of another one. New work on the branch is a new proposal.
#[test]
fn an_agent_rejects_a_proposal() {
    let base = temp_dir("promote-reject");
    let (_, _) = proposal(&base);
    let reject = |t: &mut Track, branch: &str| {
        let listed = send(t, "view.list_proposals@1", obj(&[]));
        let Some(CValue::Arr(rows)) = &listed.result else { panic!("{listed:?}") };
        let row = rows.iter().find(|r| text_at(r, &["branch"]).as_deref() == Some(branch)).unwrap();
        let part = |key: &str| s(&text_at(row, &[key]).unwrap());
        let params = obj(&[("id", part("id")), ("head", part("head")), ("reason", s("not needed"))]);
        committed(send(t, "view.reject_proposal@1", params));
    };
    // By another session of an agent, which has done nothing else and so proposes nothing.
    let mut t = agent(&base);
    reject(&mut t, BRANCH);
    assert_eq!((state_of(&mut t, BRANCH), state_of(&mut t, "agent/claude/2")), ("rejected".into(), "none".into()));
    // By the one that made it, on the very branch.
    let more = group(&mut t, "more");
    assert_eq!(state_of(&mut t, "agent/claude/2"), "open");
    reject(&mut t, "agent/claude/2");
    assert_eq!(state_of(&mut t, "agent/claude/2"), "rejected");
    drop(t);
    let mut t = script(&base, OpenMode::Write);
    assert_eq!((state_of(&mut t, BRANCH), state_of(&mut t, "agent/claude/2")), ("rejected".into(), "rejected".into()));
    drop(t);
    // The session goes on, and what it adds has not been rejected by anybody.
    let mut t = agent(&base);
    let other = group(&mut t, "other");
    reject(&mut t, "agent/claude/3");
    assert_eq!(rename(&mut t, &other), Outcome::Committed);
    assert_eq!(state_of(&mut t, "agent/claude/3"), "open");
    assert_eq!(rename(&mut t, &more), Outcome::Failed, "on another branch");
}

/// Between the undo of a promotion and its redo another agent works on: redo brings back the promotion and not what
/// nobody approved. Work that was begun on top of the promotion does not bring it back either.
#[test]
fn others_do_not_change_what_an_undo_and_a_redo_do() {
    let base = temp_dir("promote-others");
    let (_, first) = proposal(&base);
    let mut t = script(&base, OpenMode::Write);
    let params = binding(&mut t, BRANCH);
    committed(send(&mut t, PROMOTE, params));
    drop(t);
    let on_top = group(&mut agent(&base), "on top");
    let mut t = script(&base, OpenMode::Write);
    let (promoted, before) = moves(&mut t, "journal.undo@1");
    let params = binding(&mut t, "agent/claude/2");
    assert_eq!(reason(&send(&mut t, PROMOTE, params)), "capability_missing");
    assert_eq!(rename(&mut t, &first), Outcome::Failed);
    drop(t);
    let own = group(&mut agent(&base), "unapproved");
    let mut t = script(&base, OpenMode::Write);
    assert_eq!(moves(&mut t, "journal.redo@1"), (before, promoted));
    assert_eq!((rename(&mut t, &own), rename(&mut t, &on_top)), (Outcome::Failed, Outcome::Failed));
    assert_eq!(rename(&mut t, &first), Outcome::Committed);
}

/// A rejection is a step like any other: it can be undone, and then the proposal is open again.
#[test]
fn a_rejection_is_undone() {
    let base = temp_dir("reject-undone");
    proposal(&base);
    let mut t = script(&base, OpenMode::Write);
    let listed = send(&mut t, "view.list_proposals@1", obj(&[]));
    let Some(CValue::Arr(rows)) = &listed.result else { panic!("{listed:?}") };
    let part = |key: &str| s(&text_at(&rows[0], &[key]).unwrap());
    let params = obj(&[("id", part("id")), ("head", part("head")), ("reason", s("wrong part"))]);
    committed(send(&mut t, "view.reject_proposal@1", params));
    assert_eq!(state_of(&mut t, BRANCH), "rejected");
    moves(&mut t, "journal.undo@1");
    assert_eq!(state_of(&mut t, BRANCH), "open");
    moves(&mut t, "journal.redo@1");
    assert_eq!(state_of(&mut t, BRANCH), "rejected");
}

/// AC-5, REQ-008 (D-072): a script promotes as a person does, and the entry says that it was a script. One
/// undo takes the whole promotion back.
#[test]
fn ac5_a_script_promotes_and_is_named() {
    let base = temp_dir("promote-script");
    let (shared, own) = proposal(&base);
    let dir = base.join("p");
    let mut t = script(&base, OpenMode::Write);
    let params = binding(&mut t, BRANCH);
    // Claims in the parameters change nothing: they are no parameters.
    let claimed = send(&mut t, PROMOTE, with(&params, "principal", s("human:root")));
    assert_eq!(claimed.outcome, Outcome::Failed, "{claimed:?}");
    committed(send(&mut t, PROMOTE, params));
    let headers = journal_headers(&dir);
    let entry = headers.last().unwrap();
    assert_eq!(text_at(entry, &["principal", "kind"]).as_deref(), Some("script"));
    assert!(!format!("{entry:?}").contains("human"), "{entry:?}");
    assert_eq!(rename(&mut t, &own), Outcome::Committed);
    // The new name, and then the promotion.
    committed(send(&mut t, "journal.undo@1", obj(&[])));
    committed(send(&mut t, "journal.undo@1", obj(&[])));
    assert_eq!(rename(&mut t, &own), Outcome::Failed, "the group of the agent is gone from main");
    committed(send(&mut t, "journal.redo@1", obj(&[])));
    assert_eq!(rename(&mut t, &own), Outcome::Committed, "and back with one redo");
    committed(send(&mut t, "journal.undo@1", obj(&[("steps", CValue::Num(2.0))])));
    assert_eq!(rename(&mut t, &own), Outcome::Failed);
    assert_eq!(rename(&mut t, &shared), Outcome::Committed);
    drop(t);
    let mut t = script(&base, OpenMode::Read);
    let report = send(&mut t, "journal.replay_exact@1", obj(&[])).result.unwrap();
    assert_eq!(text_at(&report, &["counts", "divergent"]).as_deref(), Some("0"), "{report:?}");
    let CValue::Obj(o) = &report else { panic!() };
    let CValue::Arr(entries) = &o["entries"] else { panic!() };
    let moves: Vec<_> = entries.iter().filter(|e| text_at(e, &["command"]).unwrap().ends_with("do@1")).collect();
    assert_eq!(moves.len(), 4, "{report:?}");
    assert!(moves.iter().all(|e| text_at(e, &["outcome"]).as_deref() == Some("IDENTICAL")), "{moves:?}");
}

/// JRN.UNDO.MOVE REQ-012: a redo on main does not step onto the branch of an agent, which nobody promoted.
#[test]
fn a_redo_is_no_promotion() {
    let base = temp_dir("promote-redo");
    let (shared, own) = proposal(&base);
    let first = journal_headers(&base.join("p"));
    let first = first.iter().find(|h| text_at(h, &["branch"]).as_deref() == Some(BRANCH)).unwrap();
    let state = s(&text_at(first, &["hash"]).unwrap());
    let mut t = script(&base, OpenMode::Write);
    assert_eq!(reason(&send(&mut t, "journal.redo@1", obj(&[]))), "nothing_to_redo");
    assert_eq!(reason(&send(&mut t, "journal.redo@1", obj(&[("child", state)]))), "nothing_to_redo");
    assert_eq!(rename(&mut t, &own), Outcome::Failed);
    // What was undone on main itself comes back, also beside that branch.
    assert_eq!(rename(&mut t, &shared), Outcome::Committed);
    committed(send(&mut t, "journal.undo@1", obj(&[])));
    committed(send(&mut t, "journal.redo@1", obj(&[])));
    assert_eq!(rename(&mut t, &own), Outcome::Failed);
}

/// AC-7: what was done on main and undone again keeps nobody from a fast-forward, also where the agent began
/// with an undo of its own; and what was promoted and undone can be promoted again.
#[test]
fn ac7_undone_work_on_main_needs_no_rebase() {
    let base = temp_dir("promote-undone");
    new_project(&base);
    let mut t = script(&base, OpenMode::Write);
    group(&mut t, "shared");
    group(&mut t, "undone");
    committed(send(&mut t, "journal.undo@1", obj(&[])));
    drop(t);
    let mut a = agent(&base);
    group(&mut a, "not this");
    committed(send(&mut a, "journal.undo@1", obj(&[])));
    let own = group(&mut a, "own");
    drop(a);
    let mut t = script(&base, OpenMode::Write);
    group(&mut t, "undone as well");
    committed(send(&mut t, "journal.undo@1", obj(&[])));
    for _ in 0..2 {
        let params = binding(&mut t, BRANCH);
        let result = committed(send(&mut t, PROMOTE, params));
        assert_eq!(text_at(&result, &["promotion", "mode"]).as_deref(), Some("fast_forward"));
        assert_eq!(rename(&mut t, &own), Outcome::Committed);
        let none = binding(&mut t, BRANCH);
        assert_eq!(send(&mut t, PROMOTE, none).outcome, Outcome::Failed, "there is nothing left to promote");
        committed(send(&mut t, "journal.undo@1", obj(&[("steps", CValue::Num(2.0))])));
        assert_eq!(rename(&mut t, &own), Outcome::Failed);
    }
    // Work on main that stays needs one.
    group(&mut t, "stays");
    let params = binding(&mut t, BRANCH);
    assert_eq!(reason(&send(&mut t, PROMOTE, params)), "capability_missing");
}

/// AC-7: an export on main that an undo went over changed nothing, so an agent that began behind it is not kept
/// from a fast-forward.
#[test]
fn ac7_an_export_that_was_passed_over_needs_no_rebase() {
    let base = temp_dir("promote-export");
    new_project(&base);
    let mut t = script(&base, OpenMode::Write);
    group(&mut t, "first");
    let at = |i: u32| CValue::Arr([f64::from(i % 2), f64::from(i / 2), 0.0].map(CValue::Num).to_vec());
    let points = CValue::Arr((0..4).map(at).collect());
    let ring = committed(send(&mut t, "geo.create_point_set@1", obj(&[("name", s("p")), ("points", points)])));
    let ring = s(&text_at(&ring, &["element"]).unwrap());
    let plane = committed(send(&mut t, "fit.ls_plane@1", obj(&[("element", ring), ("name", s("plane"))])));
    let step = obj(&[
        ("elements", CValue::Arr(vec![s(&text_at(&plane, &["element"]).unwrap())])),
        ("target", s("root:work/plane.step")),
        ("unit", s("mm")),
        ("frame", s("world")),
    ]);
    committed(send(&mut t, "export.cad_step@1", step));
    drop(t);
    let own = group(&mut agent(&base), "own");
    let mut t = script(&base, OpenMode::Write);
    // Back over the export and the plane, and forth to the plane.
    committed(send(&mut t, "journal.undo@1", obj(&[])));
    committed(send(&mut t, "journal.redo@1", obj(&[])));
    let params = binding(&mut t, BRANCH);
    let result = committed(send(&mut t, PROMOTE, params));
    assert_eq!(text_at(&result, &["promotion", "mode"]).as_deref(), Some("fast_forward"));
    assert_eq!(rename(&mut t, &own), Outcome::Committed);
}
