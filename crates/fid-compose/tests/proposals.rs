//! The brief of an agent on real projects (spec nodes AGENT.PROPOSE.BRIEF, IMPACT and SHOW): what is written, on which
//! branch, by whom, and what a read leaves behind.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::path::Path;

const C3: &str = "00000000-0000-7000-8000-000000000103";

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn open(mut host: InProcessHost) -> Track {
    host.open_project(ProjectRef::Handle("root:projects/p".to_string()), OpenMode::Write).unwrap();
    tracker(host.into_transport())
}

fn agent(base: &Path, client: &str) -> Track {
    let roots = roots("projects", "export", base);
    open(InProcessHost::with_agent(plain_host(), client, roots, Composition::workspace().unwrap()).unwrap())
}

fn script(base: &Path) -> Track {
    open(host(plain_host(), PortKind::Cli, roots("projects", "export", base)))
}

fn group(t: &mut Track, name: &str) {
    let made = send(t, "project.create_group@1", obj(&[("name", s(name))]));
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
}

fn brief(file: &str) -> CValue {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/agent/propose").join(file);
    fid_canon::parse(&std::fs::read(path).unwrap()).unwrap()
}

fn attach(t: &mut Track, branch: &str, brief: CValue) -> Envelope {
    send(t, "agent.attach_brief@1", obj(&[("branch", s(branch)), ("brief", brief)]))
}

fn show(t: &mut Track, branch: &str) -> CValue {
    let shown = send(t, "agent.show_brief@1", obj(&[("branch", s(branch))]));
    assert_eq!(shown.outcome, Outcome::Computed, "{shown:?}");
    shown.result.unwrap()
}

/// A shown brief without its marks: every text of the agent is `{"text": …, "untrusted": true}`.
fn unmarked(v: &CValue) -> CValue {
    match v {
        CValue::Obj(o) if o.contains_key("untrusted") => {
            assert!(o.len() == 2 && o["untrusted"] == CValue::Bool(true), "{o:?}");
            o["text"].clone()
        }
        CValue::Obj(o) => CValue::Obj(o.iter().map(|(k, v)| (k.clone(), unmarked(v))).collect()),
        CValue::Arr(a) => CValue::Arr(a.iter().map(unmarked).collect()),
        other => other.clone(),
    }
}

fn verdict(t: &mut Track, branch: &str) -> String {
    text_at(&show(t, branch), &["verdict"]).unwrap()
}

fn said(e: &Envelope) -> String {
    format!("{:?}", e.error)
}

/// BRIEF AC-1, AC-5 and SHOW AC-1 to AC-3 and AC-6, on the branch that the session of the agent has.
#[test]
fn an_agent_attaches_a_brief_to_its_own_branch() {
    let base = temp_dir("brief-own");
    let dir = new_project(&base);
    let own = "agent/claude/1";
    let mut t = agent(&base, "claude");
    // Nothing is there to describe before the first command.
    let early = attach(&mut t, own, brief("brief-valid.json"));
    assert!(said(&early).contains("unknown_branch"), "{early:?}");
    assert!(journal_headers(&dir).is_empty());
    group(&mut t, "one");
    assert_eq!(verdict(&mut t, own), "brief_missing");

    let before = journal_headers(&dir);
    let made = attach(&mut t, own, brief("brief-valid.json"));
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    let headers = journal_headers(&dir);
    assert_eq!(headers.len(), before.len() + 1);
    let (last, entry) = (before.last().unwrap(), headers.last().unwrap());
    let bound = text_at(made.result.as_ref().unwrap(), &["bound_head"]).unwrap();
    assert_eq!(Some(bound), text_at(last, &["hash"]), "the head just before the entry");
    assert_eq!(text_at(entry, &["branch"]).unwrap(), own);
    assert_eq!(text_at(entry, &["principal", "kind"]).unwrap(), "agent");
    assert_eq!(text_at(entry, &["command", "class"]).unwrap(), "W1");

    // Shown as it was given, beside the impact, and nothing is written by that.
    let shown = show(&mut t, own);
    assert_eq!(text_at(&shown, &["verdict"]).unwrap(), "complete");
    let CValue::Obj(o) = &shown else { panic!() };
    assert_ne!(o["brief"], brief("brief-valid.json"), "its texts are marked");
    assert_eq!(unmarked(&o["brief"]), brief("brief-valid.json"));
    assert_eq!(text_at(&shown, &["impact", "target"]).unwrap(), "main");
    let impact = send(&mut t, "agent.compute_impact@1", obj(&[("branch", s(own))]));
    assert_eq!(impact.result.as_ref(), Some(&o["impact"]), "{impact:?}");
    assert_eq!(journal_headers(&dir).len(), headers.len());

    // A command after it makes it stale, and the next brief is current again.
    group(&mut t, "two");
    assert_eq!(verdict(&mut t, own), "stale");
    assert_eq!(attach(&mut t, own, brief("brief-valid-2.json")).outcome, Outcome::Committed);
    let CValue::Obj(o) = show(&mut t, own) else { panic!() };
    assert_eq!((unmarked(&o["brief"]), &o["verdict"]), (brief("brief-valid-2.json"), &s("complete")));
    // Nor does it describe a branch whose last command was taken back.
    assert_eq!(send(&mut t, "journal.undo@1", obj(&[])).outcome, Outcome::Committed);
    assert_eq!(verdict(&mut t, own), "stale");
    drop(t);

    // Whoever looks later finds the same.
    let mut t = script(&base);
    assert_eq!(verdict(&mut t, own), "stale");
}

/// BRIEF AC-2 and AC-3, and the ways round the rule that an agent writes on its own branch.
#[test]
fn a_brief_goes_nowhere_else() {
    let base = temp_dir("brief-elsewhere");
    let dir = new_project(&base);
    let mut other = agent(&base, "other");
    group(&mut other, "theirs");
    drop(other);
    let mut t = agent(&base, "claude");
    group(&mut t, "mine");
    let entries = journal_headers(&dir).len();
    let good = || brief("brief-valid.json");

    assert!(said(&attach(&mut t, "main", good())).contains("not_agent_branch"));
    assert!(said(&attach(&mut t, "agent/nobody/1", good())).contains("unknown_branch"));
    let theirs = attach(&mut t, "agent/other/1", good());
    assert!(said(&theirs).contains("not the branch of this session"), "{theirs:?}");

    // The schema of the command is checked first and names the first field that is wrong. The library names all
    // of them (`crates/fid-agent/tests/propose_brief.rs`, AC-3).
    let bad = attach(&mut t, "agent/claude/1", brief("brief-bad.json"));
    assert!(said(&bad).contains("/brief/confidence"), "{bad:?}");
    let CValue::Obj(mut extra) = good() else { panic!() };
    extra.insert("score".into(), CValue::Num(0.9));
    assert!(said(&attach(&mut t, "agent/claude/1", CValue::Obj(extra))).contains("score"));
    drop(t);

    // A script commits to main, whatever branch it names.
    let mut t = script(&base);
    let refused = attach(&mut t, "agent/claude/1", good());
    assert!(said(&refused).contains("not_agent_branch"), "{refused:?}");
    assert_eq!(journal_headers(&dir).len(), entries, "nothing was written");

    // The impact and the brief of a branch that is no proposal.
    for (command, main) in [("agent.compute_impact@1", "no_target"), ("agent.show_brief@1", "unknown_branch")] {
        assert!(said(&send(&mut t, command, obj(&[("branch", s("main"))]))).contains(main), "{command}");
        let unknown = send(&mut t, command, obj(&[("branch", s("agent/nobody/1"))]));
        assert!(said(&unknown).contains("unknown_branch"), "{unknown:?}");
    }
}

/// SHOW AC-4 on a real journal: a claim about something that the branch does not change.
#[test]
fn a_wrong_claim_is_shown() {
    let base = temp_dir("brief-claim");
    new_project(&base);
    let mut t = agent(&base, "claude");
    group(&mut t, "one");
    let CValue::Obj(mut b) = brief("brief-valid.json") else { panic!() };
    b.insert("claimed_characteristics".into(), CValue::Arr(vec![s(C3)]));
    assert_eq!(attach(&mut t, "agent/claude/1", CValue::Obj(b)).outcome, Outcome::Committed);
    let CValue::Obj(o) = show(&mut t, "agent/claude/1") else { panic!() };
    assert_eq!(o["mismatches"], CValue::Arr(vec![obj(&[("id", s(C3)), ("kind", s("claimed_not_changed"))])]));
    assert_eq!(o["verdict"], s("complete"));
}

const HIDDEN: &str = "FIDRT-5CR1PTADVERSARY00000000000";

/// Every text with `HIDDEN` in it, each with whether something above it says that it is untrusted.
fn found(v: &CValue, marked: bool, out: &mut Vec<bool>) {
    match v {
        CValue::Str(t) if t.contains(HIDDEN) => out.push(marked),
        CValue::Arr(items) => items.iter().for_each(|i| found(i, marked, out)),
        CValue::Obj(o) => {
            let whole = marked || o.get("untrusted") == Some(&CValue::Bool(true));
            o.iter().for_each(|(k, i)| found(i, whole || k == "untrusted", out));
        }
        _ => {}
    }
}

/// D-103: a request may carry any text of an agent, so whatever shows one says whose text it is: in the
/// proposal the parameters stand under `untrusted`. The list of requests has no handler here yet; what stands
/// below for it (it names the agent as requester and gives no text unmarked) runs from the day it has one.
#[test]
fn a_shown_request_says_that_its_text_is_from_an_agent() {
    let base = temp_dir("brief-request");
    new_project(&base);
    let mut t = script(&base);
    group(&mut t, "first");
    drop(t);
    let mut t = agent(&base, "claude");
    let params = obj(&[("template", s(HIDDEN)), ("expected_digest", s("x")), ("note", s(HIDDEN))]);
    let filed = send(&mut t, FILE_REQUEST, asked("migrate.adopt_form_map@1", params));
    assert_eq!(filed.outcome, Outcome::RequestFiled, "{filed:?}");
    drop(t);

    let mut t = script(&base);
    let list = send(&mut t, "view.list_proposals@1", obj(&[]));
    let Some(CValue::Arr(proposals)) = &list.result else { panic!("{list:?}") };
    let id = text_at(&proposals[0], &["id"]).unwrap();
    let shown = send(&mut t, "view.show_proposal@1", obj(&[("id", s(&id))]));
    assert_eq!(shown.outcome, Outcome::Computed, "{shown:?}");
    let mut texts = Vec::new();
    found(shown.result.as_ref().unwrap(), false, &mut texts);
    assert!(texts.len() >= 2 && texts.iter().all(|marked| *marked), "{shown:?}");

    if fid_compose::unwired_list().iter().any(|(id, _)| id == "request.list_requests@1") {
        return;
    }
    let requests = send(&mut t, "request.list_requests@1", obj(&[]));
    let result = requests.result.as_ref().unwrap_or_else(|| panic!("{requests:?}"));
    let CValue::Obj(o) = result else { panic!() };
    let CValue::Arr(all) = &o["requests"] else { panic!("{o:?}") };
    assert_eq!(text_at(&all[0], &["requester", "kind"]).as_deref(), Some("agent"), "{all:?}");
    let mut texts = Vec::new();
    found(result, false, &mut texts);
    assert!(texts.iter().all(|marked| *marked), "{result:?}");
}

/// What the Inbox shows of its only proposal.
fn inbox(t: &mut Track) -> CValue {
    let list = send(t, "view.list_proposals@1", obj(&[]));
    let Some(CValue::Arr(proposals)) = &list.result else { panic!("{list:?}") };
    assert_eq!(proposals.len(), 1, "{proposals:?}");
    let id = text_at(&proposals[0], &["id"]).unwrap();
    let shown = send(t, "view.show_proposal@1", obj(&[("id", s(&id))]));
    assert_eq!(shown.outcome, Outcome::Computed, "{shown:?}");
    shown.result.unwrap()
}

/// VIZ.INBOX.DIFF: the first command of a project may be that of an agent, and a proposal may change
/// what is no result record. The Inbox shows both, and calls nothing missing that is there.
#[test]
fn the_inbox_shows_ordinary_elements_also_on_an_empty_main() {
    for with_main in [false, true] {
        let base = temp_dir(if with_main { "inbox-main" } else { "inbox-empty" });
        new_project(&base);
        if with_main {
            let mut t = script(&base);
            group(&mut t, "first");
        }
        let mut t = agent(&base, "claude");
        group(&mut t, "one");
        drop(t);
        let shown = inbox(&mut script(&base));
        let CValue::Obj(o) = &shown else { panic!() };
        assert_eq!(o["results"], CValue::Arr(vec![]), "{shown:?}");
        let CValue::Obj(semantic) = &o["semantic"] else { panic!() };
        let CValue::Arr(added) = &semantic["added"] else { panic!("{semantic:?}") };
        assert_eq!(added.len(), 1, "{shown:?}");
        let CValue::Arr(commands) = &o["commands"] else { panic!() };
        assert_eq!(commands.len(), 1, "{shown:?}");
        let zero = text_at(&shown, &["visual", "target_head"]).unwrap() == fid_types::Digest::TOMBSTONE.as_str();
        assert_eq!(zero, !with_main, "{shown:?}");
    }
}

/// What is no result record is not listed. The impact has to say that there is something.
#[test]
fn an_empty_impact_does_not_hide_other_changes() {
    let base = temp_dir("brief-imported");
    new_project(&base);
    let mut t = agent(&base, "claude");
    group(&mut t, "one");
    let impact = |t: &mut Track| {
        let made = send(t, "agent.compute_impact@1", obj(&[("branch", s("agent/claude/1"))]));
        let CValue::Obj(o) = made.result.unwrap_or_else(|| panic!("{:?}", made.error)) else { panic!() };
        (o["characteristics"].clone(), o["other_changes"].clone())
    };
    let none = CValue::Arr(vec![]);
    assert_eq!(impact(&mut t), (none.clone(), CValue::Num(1.0)));
    let points = CValue::Arr(
        [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
            .iter()
            .map(|p| CValue::Arr(p.iter().map(|n| CValue::Num(*n)).collect()))
            .collect(),
    );
    let made = send(&mut t, "geo.create_point_set@1", obj(&[("name", s("measured")), ("points", points)]));
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    // The group, the element of the point set, and its value, which is an entity of its own.
    assert_eq!(impact(&mut t), (none, CValue::Num(3.0)));
}

/// No request for what this program cannot run: a request for a command that changes a controlled record or that was
/// reserved for a person gets as far as the parameters, or is refused with the words for a command that does not exist
/// if there is no adapter for it. Nothing is written either way.
#[test]
fn an_agent_asks_only_for_commands_that_there_are() {
    let base = temp_dir("asks-what-runs");
    new_project(&base);
    let mut t = agent(&base, "claude");
    let words = |t: &mut Track, id: &str| {
        let e = send(t, FILE_REQUEST, asked(id, obj(&[])));
        let error = e.error.unwrap_or_else(|| panic!("{id}: {:?}", e.outcome));
        (error.message.replace(id.split_once('@').unwrap().0, "<name>"), e.request_id)
    };
    let absent = words(&mut t, "demo.nothing@1");
    assert!(absent.0.contains("unknown command"), "{absent:?}");
    let without: Vec<&str> = fid_compose::UNWIRED.iter().map(|(id, _)| *id).collect();
    let before = journal_headers(&base.join("p")).len();
    let (mut filed, mut refused) = (0, Vec::new());
    for def in fid_registry_build::SOURCES.iter().flat_map(|s| (s.defs)().unwrap()) {
        let seen = fid_bus::policy::projection::mcp_projection(&def) == fid_registry::Projection::Exposed;
        if !seen || !(def.human_only || def.side_effect == fid_types::SideEffect::W3) {
            continue;
        }
        let id = format!("{}@{}", def.id, def.major);
        if without.contains(&id.as_str()) {
            assert_eq!(words(&mut t, &id), absent, "{id}");
            refused.push(id);
        } else {
            // It gets as far as the parameters, of which there are none here, or is asked for without any.
            let e = send(&mut t, FILE_REQUEST, asked(&id, obj(&[("no_such_parameter", CValue::Bool(true))])));
            let message = e.error.map(|e| e.message).unwrap_or_default();
            assert!(!message.is_empty() && !message.contains("unknown command"), "{id}: {message}");
            filed += 1;
        }
    }
    assert!(filed > 5 && refused.contains(&"journal.supersede_record@1".to_string()), "{filed} {refused:?}");
    assert_eq!(journal_headers(&base.join("p")).len(), before);
}
