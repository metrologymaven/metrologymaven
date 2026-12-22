//! Replay of what agents did on branches of their own (CORE.RPL.EXEC.REPORT, D-107, CORE.BUS.ROUTE), next
//! to the work of others on main, and what a cancellation leaves of it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::{ApiReply, BusCall, BusPort, CancelFlag, PortKind};
use fid_canon::CValue;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_store::OpenMode;
use fid_surface::Outcome;
use fid_types::CommandId;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn opened(mut host: InProcessHost, mode: OpenMode) -> InProcessHost {
    host.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    host
}

fn agent(base: &Path) -> Track {
    let roots = roots("work", "export", base);
    let host = InProcessHost::with_agent(plain_host(), "Claude", roots, Composition::workspace().unwrap()).unwrap();
    tracker(opened(host, OpenMode::Write).into_transport())
}

fn script(base: &Path, mode: OpenMode) -> InProcessHost {
    opened(host(plain_host(), PortKind::Cli, roots("work", "export", base)), mode)
}

fn person(base: &Path) -> Track {
    let mut person = host(confirming_host(), PortKind::Cli, roots("work", "export", base));
    person.confirm_human().unwrap();
    tracker(opened(person, OpenMode::Write).into_transport())
}

fn committed(t: &mut Track, command: &str, params: &[(&str, CValue)]) -> CValue {
    let e = send(t, command, obj(params));
    assert_eq!(e.outcome, Outcome::Committed, "{command}: {e:?}");
    e.result.unwrap_or(CValue::Null)
}

fn group(t: &mut Track, name: &str) -> String {
    text_at(&committed(t, "project.create_group@1", &[("name", s(name))]), &["group"]).unwrap()
}

fn part(t: &mut Track) {
    committed(t, "project.create_part@1", &[("label", s("P"))]);
}

fn rename(t: &mut Track, id: &str, name: &str) {
    committed(t, "project.rename_element@1", &[("id", s(id)), ("name", s(name))]);
}

/// The outcomes of the entries and head moves, and the aggregate.
fn replay(base: &Path, branch: &str) -> (Vec<String>, String, CValue) {
    let mut t = tracker(script(base, OpenMode::Read).into_transport());
    let e = send(&mut t, "journal.replay_exact@1", obj(&[("branch", s(branch))]));
    assert_eq!(e.outcome, Outcome::Computed, "{e:?}");
    let report = e.result.unwrap();
    let CValue::Obj(o) = &report else { panic!() };
    let CValue::Arr(entries) = &o["entries"] else { panic!() };
    let outcomes = entries.iter().map(|e| text_at(e, &["outcome"]).unwrap()).collect();
    (outcomes, text_at(&report, &["aggregate"]).unwrap(), report)
}

/// Two sessions of an agent, a script and a person, each on what the others left. The second branch of the
/// agent begins where main is by then.
fn work(base: &Path) {
    new_project(base);
    let mut t = tracker(script(base, OpenMode::Write).into_transport());
    let shared = group(&mut t, "shared");
    part(&mut t);
    drop(t);
    let mut t = agent(base);
    // The first entry makes the branch.
    part(&mut t);
    let own = group(&mut t, "own");
    rename(&mut t, &shared, "of the agent");
    rename(&mut t, &own, "again");
    committed(&mut t, "journal.undo@1", &[]);
    rename(&mut t, &own, "once more");
    drop(t);
    let mut t = person(base);
    part(&mut t);
    rename(&mut t, &shared, "of a person");
    drop(t);
    let mut t = agent(base);
    rename(&mut t, &shared, "after the person");
    part(&mut t);
}

/// What an agent recorded is run again as an agent on that branch, and what is on main is not touched by it.
#[test]
fn the_work_of_agents_on_their_branches_replays() {
    let base = temp_dir("replay-agents");
    work(&base);
    let headers = journal_headers(&base.join("p"));
    let on = |branch: &str| {
        let own = headers.iter().filter(|h| text_at(h, &["branch"]).as_deref() == Some(branch));
        own.filter(|h| ["command", "head_move"].contains(&text_at(h, &["kind"]).unwrap().as_str())).count()
    };
    for (branch, entries) in [("main", 4), ("agent/claude/1", 6), ("agent/claude/2", 2)] {
        assert_eq!(on(branch), entries, "{branch}");
        let (outcomes, aggregate, report) = replay(&base, branch);
        assert_eq!(outcomes, vec!["IDENTICAL"; entries], "{branch}: {report:?}");
        assert_eq!(aggregate, "IDENTICAL", "{branch}: {report:?}");
    }
    assert_eq!(journal_headers(&base.join("p")), headers);
}

/// Asks to stop after it was looked at so often.
struct After(AtomicUsize);

impl CancelFlag for After {
    fn is_cancelled(&self) -> bool {
        let left = self.0.load(Ordering::SeqCst);
        self.0.store(left.saturating_sub(1), Ordering::SeqCst);
        left == 0
    }
}

/// Whenever a replay is stopped, it never says that something differs, and never that all is the same.
#[test]
fn a_stopped_replay_of_an_agent_branch_accuses_nobody() {
    let base = temp_dir("replay-agents-stop");
    work(&base);
    let headers = journal_headers(&base.join("p"));
    let mut port = script(&base, OpenMode::Read).into_port();
    let call = BusCall {
        command: CommandId::parse("journal.replay_exact@1").unwrap(),
        params: obj(&[("branch", s("agent/claude/1"))]),
        dry_run: false,
    };
    let (mut looks, mut stopped, mut done) = (0, 0, false);
    while !done {
        match port.call_cancellable(&call, Arc::new(After(AtomicUsize::new(looks)))) {
            ApiReply::Failed(e) => {
                assert_eq!(e.code(), "cancelled", "{looks}: {e:?}");
                stopped += 1;
            }
            ApiReply::Computed { result: Some(report) } => {
                let text = format!("{report:?}");
                assert!(!text.contains("DIVERGENT"), "{looks}: {text}");
                let cancelled = text.contains("\"cancelled\": Bool(true)");
                let same = text_at(&report, &["aggregate"]).unwrap() == "IDENTICAL";
                assert_eq!(same, !cancelled, "{looks}: {text}");
                stopped += usize::from(cancelled);
                done = same;
            }
            other => panic!("{looks}: {other:?}"),
        }
        looks = looks * 5 / 4 + 1;
    }
    assert!(stopped > 5, "{stopped}");
    drop(port);
    assert_eq!(journal_headers(&base.join("p")), headers);
}
