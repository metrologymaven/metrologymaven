//! The ID of a person on Windows is the SID of the account, with a capital `S`. Every command has to take it,
//! so this runs on every system.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::port::SessionHost;
use fid_bus::principal::OsUser;
use fid_bus_api::PortKind;
use fid_compose::{ProjectRef, SystemUpgradeClock};
use fid_store::OpenMode;
use fid_surface::Outcome;
use std::sync::Arc;

const SID: &str = "S-1-5-21-1-2-3-1001";

#[test]
fn a_person_with_a_sid_makes_an_alignment_and_reads_it_back() {
    let base = temp_dir("windows-user");
    new_project(&base);
    // A program each time, as from the command line.
    let run = |command: &str, params: &str| {
        let user = OsUser::new(SID).unwrap();
        let session = Arc::new(SessionHost::new(user, None, Box::new(SystemUpgradeClock)).unwrap());
        let mut host = host(session, PortKind::Cli, roots("work", "export", &base));
        host.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        let envelope = send(&mut tracker(host.into_transport()), command, fid_canon::parse(params.as_bytes()).unwrap());
        assert!(matches!(envelope.outcome, Outcome::Committed | Outcome::Computed), "{command}: {envelope:?}");
        envelope.result.unwrap()
    };
    let made = run(
        "align.set_matrix@1",
        r#"{"direction":"data_to_reference","form":"matrix4","length_unit":"mm","matrix":["0","-1","0","100","1","0","0","0","0","0","1","0","0","0","0","1"],"order":"row_major"}"#,
    );
    let id = text_at(&made, &["alignment"]).unwrap();
    run("align.set_active@1", &format!(r#"{{"alignment":"{id}"}}"#));
    let read = run("align.get_alignment@1", &format!(r#"{{"id":"{id}"}}"#));
    let whole = String::from_utf8(fid_canon::to_canonical_bytes(&read).unwrap()).unwrap();
    assert!(whole.contains(&format!(r#""principal":"{SID}""#)) && whole.contains(r#""active":true"#), "{whole}");
    std::fs::remove_dir_all(base).unwrap();
}
