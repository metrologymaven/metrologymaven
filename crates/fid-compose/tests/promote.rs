//! CORE.JRN.BR.PROMO on real projects: a person adopts what an agent did on its own branch, and
//! nobody else can.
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

/// AC-4 and AC-5: neither an agent nor a script moves main. The agent's own way is the request,
/// which is an entry on its branch and moves nothing; its call of the promotion only files one.
#[test]
fn ac5_only_a_person_promotes() {
    let base = temp_dir("promote-gate");
    let (_, own) = proposal(&base);
    let dir = base.join("p");
    let main_of =
        |dir: &Path| journal_headers(dir).iter().filter(|h| text_at(h, &["branch"]).as_deref() == Some("main")).count();
    let before = main_of(&dir);
    let mut t = script(&base, OpenMode::Write);
    let params = binding(&mut t, BRANCH);
    assert_eq!(reason(&send(&mut t, PROMOTE, params.clone())), "human_only");
    assert_eq!(reason(&send(&mut t, PROTECTED, with(&params, "assertion", s("me")))), "class_forbidden");
    drop(t);

    let mut t = agent(&base);
    // This session has a branch of its own, so it cannot speak for the other one.
    assert_eq!(reason(&send(&mut t, REQUEST, params.clone())), "false");
    let more = group(&mut t, "more");
    let mine = binding(&mut t, "agent/claude/2");
    let asked = committed(send(&mut t, REQUEST, with(&mine, "note", s("please adopt this"))));
    assert_eq!(text_at(&asked, &["request", "source"]).as_deref(), Some("agent/claude/2"));
    let current = binding(&mut t, "agent/claude/2");
    let filed = send(&mut t, PROMOTE, current.clone());
    assert_ne!(filed.outcome, Outcome::Committed, "{filed:?}");
    assert_ne!(filed.outcome, Outcome::Computed, "{filed:?}");
    // Claims in the parameters change nothing: they are no parameters.
    let claimed = send(&mut t, PROMOTE, with(&current, "principal", s("human:root")));
    assert_eq!(claimed.outcome, Outcome::Failed, "{claimed:?}");
    drop(t);
    assert_eq!(main_of(&dir), before, "the head of main moved");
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
    // A protected main takes no plain promotion, and the protected one needs an assertion nobody checks yet.
    committed(send(&mut t, "journal.protect_branch@1", obj(&[("branch", s("main"))])));
    let now = binding(&mut t, BRANCH);
    assert_eq!(reason(&send(&mut t, PROMOTE, now.clone())), "target_protected");
    let asserted = send(&mut t, PROTECTED, with(&now, "assertion", s("me")));
    assert_eq!(reason(&asserted), "capability_missing");
}
