//! AUTO.MCP.SESS: a command that the bus of this process runs inside its send is stopped by the client, and the
//! client hears how far it is.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_mcp::modes::worker::{Report, RunningCall, WorkerTransport};
use fid_mcp::McpTransport;
use fid_surface::jobs::{BusEvent, BusRequest, BusTransport, KeySource, Purpose, SendError, SystemKeySource, Uuid};
use fid_surface::{Envelope, Outcome};
use fid_types::CommandId;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Call {
    runs: AtomicBool,
    stop: AtomicBool,
    report: Mutex<Option<Box<Report>>>,
}

impl RunningCall for Call {
    fn begin(&self) {
        self.stop.store(false, Ordering::SeqCst);
        self.runs.store(true, Ordering::SeqCst);
    }
    fn end(&self) {
        self.runs.store(false, Ordering::SeqCst);
    }
    fn cancel(&self) -> bool {
        self.stop.store(true, Ordering::SeqCst);
        self.runs.load(Ordering::SeqCst)
    }
    fn set_report(&self, report: Box<Report>) {
        *self.report.lock().unwrap() = Some(report);
    }
}

/// Runs `sim.long@1` inside the send until it is asked to stop, and everything else at once.
struct Bus {
    call: Arc<Call>,
    events: VecDeque<BusEvent>,
}

impl BusTransport for Bus {
    fn send(&mut self, r: &BusRequest) -> Result<(), SendError> {
        let mut outcome = Outcome::Computed;
        if r.command.as_str() == "sim.long@1" {
            (self.call.report.lock().unwrap().as_ref().unwrap())(0.25, "step 1 of 4");
            while !self.call.stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            outcome = Outcome::Cancelled;
        }
        let envelope = Box::new(Envelope::bare(r.command.as_str(), outcome));
        self.events.push_back(BusEvent::Finished { key: r.key, job: r.key, envelope });
        Ok(())
    }
    fn recv(&mut self) -> Option<BusEvent> {
        self.events.pop_front()
    }
}

impl McpTransport for Bus {
    fn running_call(&self) -> Option<Arc<dyn RunningCall>> {
        Some(Arc::clone(&self.call) as Arc<dyn RunningCall>)
    }
}

fn request(purpose: Purpose, command: &str, job: Option<Uuid>) -> BusRequest {
    let job = job.map(|job| ("job".to_string(), CValue::Str(job.to_string())));
    BusRequest {
        purpose,
        key: SystemKeySource::new().next_key(),
        attempt: 0,
        command: CommandId::parse(command).unwrap(),
        params: CValue::Obj(job.into_iter().collect::<BTreeMap<_, _>>()),
        dry_run: false,
    }
}

fn next(bus: &mut WorkerTransport) -> BusEvent {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(event) = bus.recv() {
            return event;
        }
        assert!(Instant::now() < end, "nothing came");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn start(bus: &mut WorkerTransport) -> Uuid {
    bus.send(&request(Purpose::Submit, "sim.long@1", None)).unwrap();
    let BusEvent::Accepted { job, .. } = next(bus) else { panic!() };
    let BusEvent::Progress { job: about, fraction, stage } = next(bus) else { panic!() };
    assert_eq!((about, fraction, stage.as_str()), (job, 0.25, "step 1 of 4"));
    job
}

#[test]
fn a_running_command_tells_its_progress_and_stops_when_asked() {
    let mut bus = WorkerTransport::new(Bus { call: Arc::default(), events: VecDeque::new() }).unwrap();
    for _ in 0..2 {
        let job = start(&mut bus);
        bus.send(&request(Purpose::Cancel, "job.cancel_job@1", Some(job))).unwrap();
        let BusEvent::Finished { job: ended, envelope, .. } = next(&mut bus) else { panic!() };
        assert_eq!((ended, envelope.outcome), (job, Outcome::Cancelled));
        // The next one is not stopped by it.
        bus.send(&request(Purpose::Submit, "sim.short@1", None)).unwrap();
        assert!(matches!(next(&mut bus), BusEvent::Accepted { .. }));
        let BusEvent::Finished { envelope, .. } = next(&mut bus) else { panic!() };
        assert_eq!(envelope.outcome, Outcome::Computed);
    }
}

#[test]
fn closing_stops_what_runs() {
    let call = Arc::new(Call::default());
    let mut bus = WorkerTransport::new(Bus { call: Arc::clone(&call), events: VecDeque::new() }).unwrap();
    start(&mut bus);
    drop(bus);
    assert!(call.stop.load(Ordering::SeqCst) && !call.runs.load(Ordering::SeqCst));
}
