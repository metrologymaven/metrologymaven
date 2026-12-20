//! Exercise the project bus, the journal commit hook and a cold replay, with no mock CAD host.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::Outcome;

#[test]
fn group_edits_survive_reopening_the_project() {
    let base = temp_dir("cad-collections");
    new_project(&base);
    let commit = |command: &str, params: CValue| {
        let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
        h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
        let outcome = send(&mut tracker(h.into_transport()), command, params);
        assert_eq!(outcome.outcome, Outcome::Committed, "{outcome:?}");
        text_at(&outcome.result.unwrap(), &["id"]).unwrap()
    };
    let group = commit("geo.create_group@1", obj(&[("name", CValue::Str("fixtures".into()))]));
    let rename = obj(&[("group", CValue::Str(group.clone())), ("name", CValue::Str("jigs".into()))]);
    assert_eq!(commit("geo.rename_group@1", rename), group);
    assert_eq!(commit("geo.delete_group@1", obj(&[("group", CValue::Str("jigs".into()))])), group);
}
