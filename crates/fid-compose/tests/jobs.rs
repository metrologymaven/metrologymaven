//! `CORE.JOB.CMD` on the composed host: two sessions of one project, and jobs that run meanwhile.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus::port::{LocalBus, LocalPort};
use fid_bus::principal::SessionId;
use fid_bus_api::{ApiReply, BusCall, BusPort, PortKind};
use fid_canon::CValue;
use fid_compose::{Composition, JobPool, OpenedProject};
use fid_jobs::commands::{Caller, PrincipalId};
use fid_jobs::{Execution, HandlerError, JobOpts, PrincipalKind};
use fid_store::OpenMode;
use fid_types::CommandId;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn s(t: &str) -> CValue {
    CValue::Str(t.into())
}

fn port(bus: &Arc<LocalBus>, kind: PortKind) -> LocalPort {
    plain_host().open(kind, SessionId::new("jobs").unwrap(), Arc::clone(bus)).unwrap()
}

fn call(port: &mut LocalPort, command: &str, params: &[(&str, CValue)]) -> ApiReply {
    port.call(&BusCall { command: CommandId::parse(command).unwrap(), params: obj(params), dry_run: false })
}

fn computed(reply: ApiReply) -> CValue {
    let ApiReply::Computed { result: Some(result) } = reply else { panic!("{reply:?}") };
    result
}

fn refused(reply: ApiReply) -> (String, String) {
    let ApiReply::Failed(e) = reply else { panic!("{reply:?}") };
    (e.code().to_string(), e.reason().to_string())
}

/// A job that ends when it is asked to, or after `most`.
fn sleep(pool: &JobPool, owner: &Caller, most: Duration) -> String {
    let work = Execution::new(CommandId::parse("test.sleep@1").unwrap(), move |_, cancel| {
        let end = Instant::now() + most;
        while Instant::now() < end {
            if cancel.is_cancelled() {
                return Err(HandlerError::Cancelled);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(CValue::Null)
    });
    pool.service().unwrap().submit_as(owner, work, JobOpts::default()).unwrap().to_string()
}

fn state(v: &CValue) -> String {
    text_at(v, &["state"]).unwrap()
}

fn count(v: &CValue) -> usize {
    let CValue::Obj(o) = v else { panic!() };
    let CValue::Arr(jobs) = &o["jobs"] else { panic!() };
    jobs.len()
}

#[test]
fn a_session_sees_waits_for_and_cancels_its_jobs() {
    let base = temp_dir("jobs");
    let dir = new_project(&base);
    let composition = Composition::workspace().unwrap().with_roots(Roots::default());
    let pool = composition.jobs().clone();
    let composed = composition.compose_project(OpenedProject::open(&dir, OpenMode::Write).unwrap()).unwrap();
    let mut script = port(composed.bus(), PortKind::Cli);

    // The owner is found by asking the service who the session is: a job of the session itself.
    let me = {
        let id = fid_canon::digest_bytes(script.channel().identity.as_bytes()).to_string();
        Caller::new(PrincipalKind::Script, PrincipalId::parse(id.trim_start_matches("sha256:")).unwrap())
    };
    let other = Caller::new(PrincipalKind::Script, PrincipalId::parse("somebody").unwrap());
    let mine = sleep(&pool, &me, Duration::from_secs(60));
    let foreign = sleep(&pool, &other, Duration::from_secs(60));
    let job = |id: &str| [("job", s(id))];

    // AC-1, AC-5: the job of the session and no other.
    let listed = computed(call(&mut script, "job.list_jobs@1", &[]));
    assert_eq!(count(&listed), 1, "{listed:?}");
    let shown = computed(call(&mut script, "job.show_status@1", &job(&mine)));
    assert!(["running", "queued"].contains(&state(&shown).as_str()));
    // AC-3: that of somebody else is refused, and goes on.
    for command in ["job.show_status@1", "job.wait_job@1", "job.cancel_job@1"] {
        assert_eq!(refused(call(&mut script, command, &job(&foreign))).1, "not_job_owner", "{command}");
    }

    // AC-4.
    let began = Instant::now();
    let params = [("job", s(&mine)), ("timeout", CValue::Num(0.2))];
    let waited = computed(call(&mut script, "job.wait_job@1", &params));
    let CValue::Obj(o) = &waited else { panic!() };
    assert_eq!(o["timed_out"], CValue::Bool(true));
    assert!(began.elapsed() >= Duration::from_millis(190) && began.elapsed() < Duration::from_secs(5));

    // AC-2, AC-6, AC-7: one entry for the one that was cancelled, none for anything else.
    let entries = || journal_headers(&dir).len();
    assert_eq!(entries(), 0);
    let unknown = "0190a3b2-0000-7000-8000-000000000001";
    for command in ["job.show_status@1", "job.wait_job@1", "job.cancel_job@1"] {
        assert_eq!(refused(call(&mut script, command, &job(unknown))).0, "not_found", "{command}");
    }
    assert_eq!(entries(), 0);
    let reply = call(&mut script, "job.cancel_job@1", &job(&mine));
    assert!(matches!(reply, ApiReply::Committed { .. }), "{reply:?}");
    let ended = computed(call(&mut script, "job.wait_job@1", &job(&mine)));
    assert_eq!(state(&ended), "cancelled");
    assert_eq!(entries(), 1);
    assert_eq!(state(&computed(call(&mut script, "job.cancel_job@1", &job(&mine)))), "cancelled");
    assert_eq!(entries(), 1);
    assert_eq!(
        pool.service().unwrap().record(fid_jobs::commands::parse_job_id(&foreign).unwrap()).unwrap().state.as_str(),
        "running"
    );
    pool.service()
        .unwrap()
        .cancel_job(&other, &fid_jobs::commands::JobParams { job: fid_jobs::commands::parse_job_id(&foreign).unwrap() })
        .unwrap();
}

/// Where nothing can be journaled the job is not cancelled either.
#[test]
fn nothing_is_cancelled_that_cannot_be_journaled() {
    let base = temp_dir("jobs-read");
    let dir = new_project(&base);
    let composition = Composition::workspace().unwrap();
    let pool = composition.jobs().clone();
    let composed = composition.compose_project(OpenedProject::open(&dir, OpenMode::Read).unwrap()).unwrap();
    let mut script = port(composed.bus(), PortKind::Cli);
    let id = fid_canon::digest_bytes(script.channel().identity.as_bytes()).to_string();
    let me = Caller::new(PrincipalKind::Script, PrincipalId::parse(id.trim_start_matches("sha256:")).unwrap());
    let job = sleep(&pool, &me, Duration::from_secs(60));
    assert_eq!(refused(call(&mut script, "job.cancel_job@1", &[("job", s(&job))])).0, "precondition");
    let id = fid_jobs::commands::parse_job_id(&job).unwrap();
    assert!(!pool.service().unwrap().is_cancel_requested(id).unwrap());
    pool.jobs().unwrap().cancel(id).unwrap();
}

/// Two agents of one person are two: neither sees or stops the jobs of the other.
#[test]
fn the_jobs_of_another_agent_are_not_shown() {
    let base = temp_dir("jobs-clients");
    let dir = new_project(&base);
    let composition = Composition::workspace().unwrap();
    let pool = composition.jobs().clone();
    let composed = composition.compose_project(OpenedProject::open(&dir, OpenMode::Write).unwrap()).unwrap();
    let agent = |client: &str| {
        let mut port = port(composed.bus(), PortKind::Mcp);
        port.authenticate_client_for_tests(fid_bus::principal::ClientId::new(client).unwrap());
        port
    };
    let (mut alice, mut bob) = (agent("alice"), agent("bob"));
    let owner = |client: &str| {
        let id = fid_canon::digest_bytes(format!("{}\0{client}", alice.channel().identity).as_bytes()).to_string();
        Caller::new(PrincipalKind::Agent, PrincipalId::parse(id.trim_start_matches("sha256:")).unwrap())
    };
    let alices = owner("alice");
    let job = [("job", s(&sleep(&pool, &alices, Duration::from_secs(30))))];
    assert_eq!(state(&computed(call(&mut alice, "job.show_status@1", &job))), "running");
    for command in ["job.show_status@1", "job.cancel_job@1"] {
        assert_eq!(refused(call(&mut bob, command, &job)).1, "not_job_owner", "{command}");
    }
    assert_eq!(count(&computed(call(&mut bob, "job.list_jobs@1", &[]))), 0);
    let CValue::Str(id) = &job[0].1 else { panic!() };
    let job = fid_jobs::commands::JobParams { job: fid_jobs::commands::parse_job_id(id).unwrap() };
    pool.service().unwrap().cancel_job(&alices, &job).unwrap();
}
