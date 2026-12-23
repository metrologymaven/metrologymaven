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
        // An agent may ask as well, and gets the same report.
        let asked = send(&mut agent(&base), "journal.replay_exact@1", obj(&[("branch", s(branch))]));
        assert_eq!(asked.result, Some(report), "{branch}");
    }
    assert_eq!(journal_headers(&base.join("p")), headers);
}

/// What somebody did in the window of the app is a person's in the record, and replays with the rights of the window.
#[test]
fn the_work_in_the_window_replays() {
    let base = temp_dir("replay-window");
    let project = new_project(&base);
    let window = host(plain_host(), PortKind::Gui, roots("work", "export", &base));
    let mut t = tracker(opened(window, OpenMode::Write).into_transport());
    part(&mut t);
    let id = group(&mut t, "G");
    rename(&mut t, &id, "H");
    committed(&mut t, "journal.undo@1", &[]);
    drop(t);
    let headers = journal_headers(&project);
    let kinds: Vec<_> = headers.iter().filter(|h| text_at(h, &["kind"]).as_deref() == Some("command")).collect();
    assert!(kinds.len() == 3 && kinds.iter().all(|h| text_at(h, &["principal", "kind"]).as_deref() == Some("human")));
    let (outcomes, aggregate, report) = replay(&base, "main");
    assert_eq!((outcomes, aggregate.as_str()), (vec!["IDENTICAL".to_string(); 4], "IDENTICAL"), "{report:?}");
    std::fs::remove_dir_all(base).unwrap();
}

/// The proposals of the project by branch: whether main has moved since, and where the branch began.
fn proposals(base: &Path) -> Vec<(String, bool, String)> {
    let mut t = tracker(script(base, OpenMode::Read).into_transport());
    let listed = send(&mut t, "view.list_proposals@1", obj(&[])).result.unwrap();
    let CValue::Arr(all) = &listed else { panic!("{listed:?}") };
    let of = |p: &CValue| {
        let CValue::Obj(o) = p else { panic!() };
        let text = |k: &str| text_at(p, &[k]).unwrap_or_else(|| panic!("{k}: {p:?}"));
        (text("branch"), o["stale"] == CValue::Bool(true), text("base_head"))
    };
    all.iter().map(of).collect()
}

/// D-077: the header of a session is no work, so what an agent proposes is not outdated by the session that it
/// was made in, or by one that came and went. It is outdated by what somebody did on main.
#[test]
fn a_session_header_outdates_no_proposal() {
    let base = temp_dir("replay-agents-stale");
    new_project(&base);
    let mut t = tracker(script(&base, OpenMode::Write).into_transport());
    group(&mut t, "shared");
    drop(t);
    let head = |kind: &str| {
        let headers = all_headers(&base.join("p"));
        let on = |h: &&CValue| {
            text_at(h, &["branch"]).as_deref() == Some("main") && text_at(h, &["kind"]).as_deref() == Some(kind)
        };
        text_at(headers.iter().rev().find(on).unwrap(), &["hash"]).unwrap()
    };
    let work = head("command");
    for n in 1..=3 {
        group(&mut agent(&base), "of the agent");
        let expected: Vec<_> = (1..=n).map(|i| (format!("agent/claude/{i}"), false, work.clone())).collect();
        assert_eq!(proposals(&base), expected);
        let store = fid_store::Store::open(&base.join("p"), OpenMode::Read).unwrap();
        fid_compose::compare_with_full_reads(store).unwrap();
        for branch in ["main".to_string(), format!("agent/claude/{n}")] {
            assert_eq!(replay(&base, &branch).1, "IDENTICAL", "{branch}");
        }
    }
    assert_ne!(head("session_header"), work);
    let mut t = tracker(script(&base, OpenMode::Write).into_transport());
    group(&mut t, "after them");
    drop(t);
    group(&mut agent(&base), "on top");
    let stale: Vec<_> = proposals(&base).into_iter().map(|p| p.1).collect();
    assert_eq!(stale, [true, true, true, false]);
}

/// A promotion is not run again, and neither that nor what it brought to main keeps the rest of main from
/// being replayed.
#[test]
fn main_replays_after_a_promotion() {
    let base = temp_dir("replay-agents-promoted");
    new_project(&base);
    group(&mut tracker(script(&base, OpenMode::Write).into_transport()), "shared");
    let mut t = agent(&base);
    group(&mut t, "one of the agent");
    part(&mut t);
    drop(t);
    let mut t = person(&base);
    let ends = [("source", s("agent/claude/1")), ("target", s("main"))];
    let diff = send(&mut t, "journal.diff_branch@1", obj(&ends)).result.unwrap();
    let head = |side: &str| s(&text_at(&diff, &[side, "head"]).unwrap());
    let seen = [
        ("source_head", head("source")),
        ("target_head", head("target")),
        ("diff", s(&fid_canon::digest(&diff).unwrap().to_string())),
    ];
    committed(&mut t, "journal.promote_branch@1", &[&ends[..], &seen[..]].concat());
    group(&mut t, "after it");
    drop(t);
    let (outcomes, aggregate, report) = replay(&base, "main");
    // What was before it, the promotion, and what came after.
    assert_eq!(outcomes, ["IDENTICAL", "NOT_REPLAYABLE", "IDENTICAL"], "{report:?}");
    assert_eq!(aggregate, "NOT_REPLAYABLE", "{report:?}");
    assert_eq!(replay(&base, "agent/claude/1").1, "IDENTICAL");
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

/// Earlier versions moved the head by other rules: a redo on main could step onto the branch of an agent, and an
/// undo of a promotion onto the last state of the agent. A project with such a move is sound, so its replay says
/// that it cannot tell, and never that the project differs.
#[test]
fn a_move_by_older_rules_is_no_difference() {
    use fid_journal::{AiAssistance, DraftBody, EntryDraft, EntryTime, HeadMove, Manifests, PrincipalDraft};
    let hash = |h: &CValue| fid_journal::parse_digest(&text_at(h, &["hash"]).unwrap()).unwrap();
    for promoted in [false, true] {
        let base = temp_dir(&format!("replay-agents-older-{promoted}"));
        new_project(&base);
        let mut t = tracker(script(&base, OpenMode::Write).into_transport());
        group(&mut t, "shared");
        drop(t);
        let mut t = agent(&base);
        group(&mut t, "own");
        drop(t);
        if promoted {
            let mut t = tracker(script(&base, OpenMode::Write).into_transport());
            let ask = obj(&[("source", s("agent/claude/1")), ("target", s("main"))]);
            let diff = send(&mut t, "journal.diff_branch@1", ask).result.unwrap();
            let head = |side: &str| s(&text_at(&diff, &[side, "head"]).unwrap());
            let params = [
                ("source", s("agent/claude/1")),
                ("target", s("main")),
                ("source_head", head("source")),
                ("target_head", head("target")),
            ];
            committed(&mut t, "journal.promote_branch@1", &params);
        }
        let headers = journal_headers(&base.join("p"));
        let last = |branch: &str| {
            let of = |h: &&CValue| {
                text_at(h, &["branch"]).as_deref() == Some(branch)
                    && text_at(h, &["kind"]).as_deref() == Some("command")
            };
            headers.iter().rev().find(of).unwrap()
        };
        let (from, to) = (hash(last("main")), hash(last("agent/claude/1")));
        {
            let (location, lock) = fid_store::ProjectLocation::open(&base.join("p"), OpenMode::Write).unwrap();
            let journal = fid_journal::Journal::open(location, lock.unwrap(), "record").unwrap();
            let like = fid_journal::EntryHeader::from_value(headers.last().unwrap()).unwrap();
            let draft = EntryDraft {
                stream: "record".into(),
                branch: "main".into(),
                logical_parent: Some(to),
                time: EntryTime { utc: like.time.utc.clone(), mono_ns: 0, sync: "unsynced".into() },
                principal: PrincipalDraft {
                    kind: fid_types::PrincipalKind::Script,
                    identity: obj(&[("id", s("someone"))]),
                    on_behalf_of: None,
                },
                ai_assistance: AiAssistance::None,
                manifests: Manifests { ..like.manifests },
                reason: None,
                human_assertion: None,
                agent_coedited: false,
                promoted: None,
                body: DraftBody::HeadMove(HeadMove { from, to }),
            };
            journal.append(fid_journal::append::AppendRequest::new(draft)).unwrap();
        }
        let (_, aggregate, report) = replay(&base, "main");
        assert_eq!(aggregate, "NOT_REPLAYABLE", "{promoted}: {report:?}");
        assert!(format!("{report:?}").contains("an earlier version of the program moved the head"), "{report:?}");
        assert_eq!(text_at(&report, &["counts", "divergent"]).as_deref(), Some("0"), "{report:?}");
    }
}
