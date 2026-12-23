//! What moves, describes or refuses the work of an agent replays from its entry alone (D-076, 9): promotions,
//! requests, briefs and rejected proposals. Besides their parameters these commands read the journal, whose
//! newest entry each one records.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::observe::AUDITED;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::collections::BTreeSet;
use std::path::Path;

const OWN: &str = "agent/claude/1";

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn on(mut host: InProcessHost, mode: OpenMode) -> Track {
    host.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    tracker(host.into_transport())
}

fn agent(base: &Path) -> Track {
    agent_named(base, "Claude")
}

fn agent_named(base: &Path, client: &str) -> Track {
    let roots = roots("work", "export", base);
    let host = InProcessHost::with_agent(plain_host(), client, roots, Composition::workspace().unwrap());
    on(host.unwrap(), OpenMode::Write)
}

fn script(base: &Path, mode: OpenMode) -> Track {
    on(host(plain_host(), PortKind::Cli, roots("work", "export", base)), mode)
}

fn person(base: &Path) -> Track {
    let mut h = host(confirming_host(), PortKind::Cli, roots("work", "export", base));
    h.confirm_human().unwrap();
    on(h, OpenMode::Write)
}

fn done(e: Envelope) -> CValue {
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    e.result.unwrap()
}

fn group(t: &mut Track, name: &str) {
    done(send(t, "project.create_group@1", obj(&[("name", s(name))])));
}

fn file(t: &mut Track, name: &str) -> CValue {
    let filed = send(t, FILE_REQUEST, asked("project.create_group@1", obj(&[("name", s(name))])));
    assert_eq!(filed.outcome, Outcome::RequestFiled, "{filed:?}");
    s(&filed.request_id.unwrap())
}

/// The branch of the agent and main, as they are now.
fn ends(t: &mut Track, source: &str) -> Vec<(&'static str, CValue)> {
    let pair = [("source", s(source)), ("target", s("main"))];
    let diff = send(t, "journal.diff_branch@1", obj(&pair)).result.unwrap();
    let head = |side: &str| text_at(&diff, &[side, "head"]).map_or(CValue::Null, |h| s(&h));
    let seen = [("source_head", head("source")), ("target_head", head("target"))];
    let digest = s(&fid_canon::digest(&diff).unwrap().to_string());
    [&pair[..], &seen[..], &[("diff", digest)]].concat()
}

/// Every open proposal of the project: its identity and its head.
fn proposal(t: &mut Track, branch: &str) -> [(&'static str, CValue); 2] {
    let listed = send(t, "view.list_proposals@1", obj(&[])).result.unwrap();
    let CValue::Arr(all) = &listed else { panic!("{listed:?}") };
    let of = all.iter().find(|p| text_at(p, &["branch"]).as_deref() == Some(branch)).unwrap();
    ["id", "head"].map(|k| (k, s(&text_at(of, &[k]).unwrap())))
}

fn is_of_this_file(command: &str) -> bool {
    ["request.", "agent."].iter().any(|noun| command.starts_with(noun))
        || ["journal.promote_branch@1", "journal.request_promote_branch@1", "view.reject_proposal@1"].contains(&command)
}

#[test]
fn promotions_requests_and_reviews_replay_from_their_entries() {
    let base = temp_dir("replay-branches");
    new_project(&base);
    group(&mut script(&base, OpenMode::Write), "shared");
    let mut t = agent(&base);
    group(&mut t, "own");
    let brief = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/agent/propose/brief-valid.json");
    let brief = fid_canon::parse(&std::fs::read(brief).unwrap()).unwrap();
    done(send(&mut t, "agent.attach_brief@1", obj(&[("branch", s(OWN)), ("brief", brief)])));
    let (first, second) = (file(&mut t, "bores"), file(&mut t, "slots"));
    done(send(&mut t, "request.withdraw_request@1", obj(&[("request", first)])));
    let ask = [&ends(&mut t, OWN)[..], &[("note", s("ready"))]].concat();
    done(send(&mut t, "journal.request_promote_branch@1", obj(&ask)));
    drop(t);
    let mut t = person(&base);
    let now = ends(&mut t, OWN);
    done(send(&mut t, "journal.promote_branch@1", obj(&now)));
    group(&mut t, "after it");
    drop(t);
    let mut t = script(&base, OpenMode::Write);
    done(send(&mut t, "request.reject_request@1", obj(&[("reason", s("not on the drawing")), ("request", second)])));
    drop(t);
    // A second branch, which a person does not want.
    group(&mut agent(&base), "unwanted");
    let mut t = person(&base);
    let of = proposal(&mut t, "agent/claude/2");
    done(send(&mut t, "view.reject_proposal@1", obj(&[&of[..], &[("reason", s("no"))]].concat())));
    drop(t);

    let headers = journal_headers(&base.join("p"));
    let mut t = script(&base, OpenMode::Read);
    let (mut run, mut wrong) = (BTreeSet::new(), Vec::new());
    for branch in ["main", OWN, "agent/claude/2"] {
        let report = send(&mut t, "journal.replay_exact@1", obj(&[("branch", s(branch))])).result.unwrap();
        let CValue::Obj(o) = &report else { panic!() };
        let CValue::Arr(entries) = &o["entries"] else { panic!() };
        for e in entries {
            let Some(command) = text_at(e, &["command"]) else { continue };
            let same = text_at(e, &["outcome"]).as_deref() == Some("IDENTICAL");
            if same != AUDITED.contains(&command.as_str()) {
                wrong.push(format!("{branch}: {e:?}"));
            }
            run.insert(command);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert_eq!(journal_headers(&base.join("p")), headers);
    // Whatever of these the list has is run here.
    let missing: Vec<_> = AUDITED.iter().filter(|c| is_of_this_file(c) && !run.contains(**c)).collect();
    assert!(missing.is_empty(), "audited and not run here: {missing:?}");
    std::fs::remove_dir_all(&base).unwrap();
}

/// An agent may promote what it made and what another agent made (D-072). The entry stands on main, where an
/// agent makes no other entry, and nothing in it names the branch of the session that promoted.
#[test]
fn a_promotion_of_an_agent_replays_when_an_agent_made_the_work() {
    let base = temp_dir("replay-branches-agents");
    new_project(&base);
    group(&mut script(&base, OpenMode::Write), "shared");
    let mut t = agent(&base);
    group(&mut t, "own");
    let now = ends(&mut t, OWN);
    done(send(&mut t, "journal.promote_branch@1", obj(&now)));
    group(&mut t, "for another agent");
    drop(t);
    let mut t = agent_named(&base, "Codex");
    let now = ends(&mut t, "agent/claude/2");
    done(send(&mut t, "journal.promote_branch@1", obj(&now)));
    drop(t);
    let mut t = script(&base, OpenMode::Read);
    let report = send(&mut t, "journal.replay_exact@1", obj(&[("branch", s("main"))])).result.unwrap();
    let CValue::Obj(o) = &report else { panic!() };
    let CValue::Arr(entries) = &o["entries"] else { panic!() };
    let promoted = |e: &&CValue| text_at(e, &["command"]).as_deref() == Some("journal.promote_branch@1");
    let outcomes: Vec<_> = entries.iter().filter(promoted).map(|e| text_at(e, &["outcome"]).unwrap()).collect();
    assert_eq!(outcomes, ["IDENTICAL"; 2], "{report:?}");
    std::fs::remove_dir_all(&base).unwrap();
}
