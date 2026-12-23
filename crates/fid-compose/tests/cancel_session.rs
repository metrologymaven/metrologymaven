//! AUTO.MCP.SESS on a real project: a client stops a command that is running, and goes on.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_canon::CValue;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_mcp::modes::worker::WorkerTransport;
use fid_store::OpenMode;
use fid_surface::jobs::{InstantClock, State, SystemKeySource, Tracker};
use fid_surface::Outcome;
use fid_types::CommandId;
use std::time::Duration;

#[test]
fn a_replay_that_runs_is_stopped_and_the_session_goes_on() {
    let base = temp_dir("cancel");
    new_project(&base);
    let roots = roots("work", "export", &base);
    let mut host = InProcessHost::with_agent(plain_host(), "Claude", roots, Composition::workspace().unwrap()).unwrap();
    host.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    let bus = WorkerTransport::new(host.into_transport()).unwrap();
    let mut t = Tracker::new(bus, InstantClock::new(), SystemKeySource::new());
    let ask = |t: &mut Tracker<_, _, _>, id: &str, params: CValue| {
        t.submit(CommandId::parse(id).unwrap(), params, Duration::from_secs(120)).unwrap()
    };
    let end = |t: &mut Tracker<_, _, _>, id| {
        while !matches!(t.state(id), Some(State::Finished(_)) | None) {
            t.pump(&mut ());
            std::thread::sleep(Duration::from_millis(1));
        }
        t.take(id).unwrap().envelope
    };
    for n in 0..150 {
        let id = ask(&mut t, "project.create_group@1", obj(&[("name", CValue::Str(format!("g{n}")))]));
        assert_eq!(end(&mut t, id).outcome, Outcome::Committed);
    }
    let on = || obj(&[("branch", CValue::Str("agent/claude/1".to_string()))]);
    let whole = std::time::Instant::now();
    let id = ask(&mut t, "journal.replay_exact@1", on());
    let done = end(&mut t, id);
    assert_eq!(done.outcome, Outcome::Computed, "{done:?}");
    let whole = whole.elapsed();

    let id = ask(&mut t, "journal.replay_exact@1", on());
    std::thread::sleep(whole / 10);
    t.pump(&mut ());
    let asked = std::time::Instant::now();
    t.request_cancel(id).unwrap();
    // It did not come to its end: that would be an answer.
    assert_eq!(end(&mut t, id).outcome, Outcome::Cancelled);
    println!("a whole replay {whole:?}, stopped after {:?}", asked.elapsed());
    let id = ask(&mut t, "project.create_group@1", obj(&[("name", CValue::Str("after".to_string()))]));
    assert_eq!(end(&mut t, id).outcome, Outcome::Committed);
}
