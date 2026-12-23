#![allow(clippy::unwrap_used, clippy::panic)]
#[cfg(feature = "gui")]
mod review;
mod support;

use fid_bus::{handler::HandlerSet, principal::ChannelKind};
use fid_canon::CValue;
#[cfg(feature = "gui")]
use fid_canon::{parse, to_canonical_bytes};
use fid_inbox::{
    actions::reject,
    command_defs,
    list::{list_proposals, State},
    UntrustedText,
};
#[cfg(feature = "gui")]
use fid_inbox::{
    diff::header::ProposalHeader,
    panel::InboxPanel,
    stale::{gate, is_stale, ApplyGate, DisabledReason},
};
#[cfg(feature = "gui")]
use fid_journal::branch::BranchName;
use fid_registry::CommandDecl;
#[cfg(feature = "gui")]
use fid_shell::{DockHost, JournalHeadEvent, PanelId, PanelUi, UiRole, UiStyleToken};
use fid_types::{
    Digest,
    SideEffect::{W1, W2},
};
#[cfg(feature = "gui")]
use std::{
    collections::BTreeSet,
    sync::Mutex,
    time::{Duration, Instant},
};
use support::*;

#[test]
fn registry_exposes_the_review_and_the_rejection() {
    let defs = command_defs().unwrap();
    fid_bus::policy::projection::authorise_projection(ChannelKind::Mcp, &defs[1]).unwrap();
    let decls = defs.iter().map(CommandDecl::from_def).collect::<Vec<_>>();
    let (bytes, _) = fid_registry::manifest::export(&decls).unwrap();
    assert!(!bytes.is_empty());
    #[cfg(feature = "gui")]
    {
        let names = fid_surface::projection::project(&bytes).unwrap();
        assert_eq!(names.commands.len(), 3);
        let show = &names.commands[2];
        assert_eq!(show.mcp_name, "view_show_proposal");
        assert_eq!(show.cli_path, ["fid", "view", "show-proposal"]);
        assert!(!show.human_only);
        let list = &names.commands[0];
        assert_eq!(list.mcp_name, "view_list_proposals");
        assert_eq!(list.cli_path, ["fid", "view", "list-proposals"]);
        assert!(!list.human_only);
        let reject = &names.commands[1];
        assert_eq!(reject.mcp_name, "view_reject_proposal");
        assert_eq!(reject.cli_path, ["fid", "view", "reject-proposal"]);
        assert_eq!(reject.mcp_projection.as_str(), "named");
        assert!(!reject.human_only);
    }
    let mut handlers = HandlerSet::new();
    let source = Source::new();
    fid_inbox::register(&mut handlers, source.clone(), source, "main".into()).unwrap();
    assert_eq!(handlers.len(), 3);
}

#[cfg(feature = "gui")]
#[test]
fn four_rows_sorted_stable_untrusted_and_literal() {
    let source = Source::new();
    let rows = source.rows();
    assert_eq!(rows.iter().map(|p| p.command_count).collect::<Vec<_>>(), [1, 1, 3, 4]);
    assert_eq!(rows[2].classes, BTreeSet::from([W1, W2]));
    assert_eq!(rows[3].classes, BTreeSet::from([W1]));
    assert_eq!(rows[0].author.client_id.as_untrusted(), "alpha");
    let hostile = rows[0].author.declared_model.as_untrusted();
    assert!(hostile.starts_with("<a href=x>"));
    let bytes = to_canonical_bytes(&list_proposals(&rows, false)).unwrap();
    assert_eq!(bytes, to_canonical_bytes(&list_proposals(&source.rows(), false)).unwrap());
    let mut host = DockHost::new(1);
    let handle = InboxPanel::new(source.clone(), source, BranchName::parse("main").unwrap()).mount(&mut host).unwrap();
    let nodes = host.render_panel(&PanelId::parse("view.inbox").unwrap()).unwrap();
    assert_eq!(handle.borrow().rows(), rows);
    let model = nodes[0].children.iter().find(|n| n.label.contains("href=x")).unwrap();
    assert_eq!(model.label, format!("\"{hostile}\""));
    assert!(!model.interactive);
    assert_eq!(model.role, UiRole::StaticText);
}

#[cfg(feature = "gui")]
#[test]
fn subscription_marks_only_old_work_and_refreshes_new_heads() {
    let source = std::sync::Arc::new(Source(Mutex::new(Record::fixture(1))));
    let mut panel = InboxPanel::new(source.clone(), source.clone(), BranchName::parse("main").unwrap());
    panel.refresh().unwrap();
    assert_eq!(panel.rows().len(), 1);
    let begin = Instant::now();
    let head = {
        let mut journal = source.0.lock().unwrap();
        let h = journal.append("main", "project.set_tags", W2, "", obj([]), vec![]);
        journal.branch("new");
        journal.append("agent/new/1", "project.set_tags", W1, "model", obj([]), vec![]);
        h
    };
    panel
        .on_head_event(&JournalHeadEvent {
            head,
            kernel_digest: None,
            manifest_digest: None,
            branch: Some("main".into()),
            seq: None,
        })
        .unwrap();
    assert!(begin.elapsed() < Duration::from_secs(1));
    assert_eq!(panel.rows().len(), 2);
    let mut old = panel.rows()[0].clone();
    assert!(old.stale && !panel.rows()[1].stale);
    assert_eq!(gate(&old, head), ApplyGate::Disabled { reason: DisabledReason::TargetMoved });
    assert_eq!(is_stale(&old, head), is_stale(&old, head));
    old.base_head = head;
    assert_eq!(gate(&old, head), ApplyGate::Enabled);
}

#[test]
fn reject_exact_head_one_human_event_replay_then_reopen() {
    let source = Source::new();
    let rows = source.rows();
    let mut reviewed = rows[0].clone();
    let gui = ctx(ChannelKind::Gui);
    reviewed.head = Digest::from_bytes([1; 32]);
    let wrong = reject::params(&reviewed, UntrustedText::new("wrong datum".into())).unwrap();
    let mismatch = reject::run(&rows, &wrong, &gui).unwrap_err();
    assert!(matches!(
        mismatch,
        fid_bus::error::BusError::Conflict(fid_bus::error::ConflictReason::ExpectedHeadMismatch, _)
    ));
    assert_eq!(mismatch.detail().as_untrusted_str(), "HeadMismatch");
    let params = reject::params(&rows[0], UntrustedText::new("wrong datum".into())).unwrap();
    // An agent and a script reject like a person (D-072), a service does not.
    for kind in [ChannelKind::Mcp, ChannelKind::Cli] {
        assert!(reject::run(&rows, &params, &ctx(kind)).is_ok());
    }
    assert!(reject::run(&rows, &params, &ctx(ChannelKind::Service)).is_err());
    for bad in [String::new(), "x".repeat(2001)] {
        assert!(reject::params(&rows[0], UntrustedText::new(bad)).is_err());
    }
    assert_eq!(source.rows(), rows);
    let (event, result) = reject::run(&rows, &params, &gui).unwrap();
    assert_eq!(event.to_value(), reject::run(&rows, &params, &gui).unwrap().0.to_value());
    assert_eq!(get(&result, "entry"), event.body());
    assert_eq!(get(event.body(), "reason"), &string("wrong datum"));
    let before = source.0.lock().unwrap().entries.clone();
    source.0.lock().unwrap().append("main", "view.reject_proposal", W2, "", params, vec![event.to_value()]);
    let history = source.rows();
    assert_eq!(history[0].state, State::Rejected);
    for (closed, n) in [(false, 3), (true, 4)] {
        let CValue::Arr(a) = list_proposals(&history, closed) else { panic!() };
        assert_eq!(a.len(), n);
    }
    {
        let mut j = source.0.lock().unwrap();
        assert_eq!(j.entries[..before.len()], before);
        assert_eq!(j.entries.len(), before.len() + 1);
        assert_eq!(j.branches.head("agent/alpha/1"), Some(rows[0].head));
        j.append("agent/alpha/1", "project.set_tags", W1, "new", obj([]), vec![]);
    }
    assert_eq!(source.rows()[0].state, State::Open);
}

#[cfg(feature = "gui")]
#[test]
fn header_has_only_quoted_agent_text_and_both_system_mismatches() {
    let value = parse(include_bytes!("../../../fixtures/viz/inbox-brief-hostile.json")).unwrap();
    let mut header = ProposalHeader::from_show_brief(&value).unwrap();
    let render = |header: &ProposalHeader| {
        let mut ui = PanelUi::new(PanelId::parse("view.inbox").unwrap());
        header.render(&mut ui);
        ui.finish()
    };
    let nodes = render(&header);
    assert_eq!(nodes[0].label, "stale");
    assert_eq!(nodes[0].fg, UiStyleToken::StatusStale);
    assert!(nodes.iter().all(|n| !n.interactive && matches!(n.role, UiRole::StaticText | UiRole::Status)));
    let labels = nodes.iter().map(|n| n.label.as_str()).collect::<Vec<_>>();
    assert!(labels.contains(&"! changed_not_claimed \"C1\""));
    assert!(labels.contains(&"! claimed_not_changed \"C3\""));
    assert!(labels.contains(&"\"<a href=x>inspect</a> [link](https://invalid.example) A\\u{200d}B\\u{202e}\\u{000a}\""));
    assert!(labels.contains(&"\"high\"") && labels.contains(&"\"both planes are constrained\""));
    assert!(!labels.contains(&"\"then check the datum\""));
    header.explain();
    assert!(render(&header).iter().any(|n| n.label.contains("then check")));
    let CValue::Obj(mut doc) = value else { panic!() };
    let Some(CValue::Obj(brief)) = doc.get_mut("brief") else { panic!() };
    brief.insert("confidence".into(), CValue::Num(0.9));
    assert!(ProposalHeader::from_show_brief(&CValue::Obj(doc)).is_err());
}
