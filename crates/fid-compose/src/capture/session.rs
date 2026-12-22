//! Recordings (`VIZ.CAPTURE.REC.SESSION`): `capture.start_recording@1`, `capture.stop_recording@1`
//! and `capture.get_recording_status@1`.
//!
//! A recording belongs to the process that started it: its observers, its clock and its policy are
//! that process's. When the process ends without a stop, the recording is over, and the journal has
//! a start entry without a stop entry. Another process never goes on with it. It reports it as
//! interrupted, and a person may still stop it, which lists what had been attached.
//!
//! What must happen around the commands (observers, the Activity Log flag, storing segments) is done
//! by [`call`], on the port that made the call and only after the entry is committed, so a refused or
//! dry call changes nothing.
use super::{allowed, bad, missing, storage, Args, DOMAIN, OPERATION};
use crate::sources::ProjectParts;
use fid_bus::{
    error::{BusError, Detail, PolicyReason},
    handler::{Event, EventType, Handler, HandlerCtx, HandlerError, StateView, ValidParams},
};
use fid_bus_api::{ApiError, ApiReply, BusCall, BusPort};
use fid_canon::CValue as V;
use fid_capture::rec::{
    policy::{RecordingPolicy, UtcInstant},
    session::{RecordingSession, Segment, SessionObserver, SourceKind, FLUSH},
};
use fid_geo_cmd::scan_def::{obj, text};
use fid_journal::stream::RecordingFlag;
use fid_project::uuid_v7;
use fid_project_cmd::SharedSource;
use fid_store::{cas::PutOpts, Store};
use fid_types::{CommandId, Digest, PrincipalKind};
use fid_view_defs::capture::{ATTACH_SEGMENT, ATTACH_TRACK, GET_RECORDING_STATUS, START_RECORDING, STOP_RECORDING};
use std::{
    collections::BTreeMap,
    fmt,
    sync::{mpsc::Receiver, Arc, Mutex, OnceLock, PoisonError, Weak},
    time::Instant,
};

/// The ID of a recording and what is still to come for it.
type Rest = (String, Receiver<Segment>);

/// What the host keeps for the recording of its project: shared by the bus, the handlers and the
/// port, and never part of a result.
#[derive(Clone, Default)]
pub struct Live {
    /// Read by the router: while it is set, R0 and R1 calls go to the Activity Log.
    pub(crate) flag: Arc<RecordingFlag>,
    observers: Vec<Arc<dyn SessionObserver>>,
    store: Arc<OnceLock<Weak<Store>>>,
    /// Observers that were not done when a recording stopped, with its ID.
    late: Arc<Mutex<Vec<Rest>>>,
}
impl fmt::Debug for Live {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Live").field("flag", &self.flag).field("observers", &self.observers.len()).finish()
    }
}
impl Live {
    pub(crate) fn observe(&mut self, observer: Arc<dyn SessionObserver>) {
        self.observers.push(observer);
    }
    fn offers(&self, kind: SourceKind) -> bool {
        self.observers.iter().any(|o| o.source() == kind)
    }
    fn runs(&self, session: &RecordingSession) -> bool {
        self.flag.recording_id().as_deref() == Some(&session.id)
    }
    fn begin(&self, session: &RecordingSession) {
        self.flag.set_recording(true, Some(&session.id));
        for o in self.observers.iter().filter(|o| session.sources.contains(&o.source())) {
            o.started(session);
        }
    }
}

fn body(event: &Event) -> Option<(&str, &BTreeMap<String, V>)> {
    let V::Obj(body) = event.body() else { return None };
    let args = Args(body);
    if event.type_id().as_str() != OPERATION || args.text("domain").ok()? != Some(DOMAIN) {
        return None;
    }
    Some((args.need("command").ok()?, body))
}

/// The last recording whose start entry has no stop entry, whether it still runs or not.
fn unfinished(events: &[(fid_canon::Digest, Arc<Event>)]) -> Option<RecordingSession> {
    let mut found = None;
    for (_, event) in events {
        match body(event) {
            Some((START_RECORDING, b)) => found = session_of(b),
            Some((STOP_RECORDING, _)) => found = None,
            _ => {}
        }
    }
    found
}
fn session_of(b: &BTreeMap<String, V>) -> Option<RecordingSession> {
    let args = Args(b);
    let V::Arr(sources) = b.get("sources")? else { return None };
    Some(RecordingSession {
        id: args.need("recording_id").ok()?.to_owned(),
        sources: sources
            .iter()
            .map(|s| if let V::Str(s) = s { SourceKind::parse(s) } else { None })
            .collect::<Option<_>>()?,
        viewport: args.text("viewport").ok()?.map(str::to_owned),
        started_mono_ns: args.need("started_mono_ns").ok()?.parse().ok()?,
        retain_until: args.text("retain_until").ok()?.map(str::to_owned),
    })
}
/// The segments attached to a recording, in the order of their entries.
fn attached(events: &[(fid_canon::Digest, Arc<Event>)], recording: &str) -> Vec<V> {
    let of = |b: &BTreeMap<String, V>| Args(b).text("recording_id").ok().flatten() == Some(recording);
    let segment = |event: &Arc<Event>| match body(event) {
        Some((ATTACH_SEGMENT | ATTACH_TRACK, b)) if of(b) => b.get("segment").cloned(),
        _ => None,
    };
    events.iter().filter_map(|(_, e)| segment(e)).collect()
}

fn mandated() -> BusError {
    BusError::Policy(PolicyReason::ClassForbidden, Detail::new("PolicyMandated: capture.recording = mandated"))
}

pub(super) struct Session {
    id: String,
    policy: RecordingPolicy,
    live: Live,
    ids: SharedSource,
}
impl Session {
    pub(super) fn new(parts: &ProjectParts, id: String) -> Self {
        let live = parts.free.live.clone();
        if let Some(scan) = &parts.scan {
            // The first project of a host is the one its user opened.
            let _ = live.store.set(Arc::downgrade(scan.store()));
        }
        Self { id, policy: parts.free.capture_policy, live, ids: Arc::clone(&parts.ids) }
    }

    fn start(&self, args: &Args) -> Result<V, BusError> {
        let Some(V::Arr(asked)) = args.0.get("sources") else { return Err(bad("InvalidParams")) };
        let mut sources = Vec::new();
        for s in asked {
            let kind = if let V::Str(s) = s { SourceKind::parse(s) } else { None };
            let kind = kind.filter(|k| !sources.contains(k)).ok_or_else(|| bad("sources are named once each"))?;
            sources.push(kind);
        }
        for kind in &sources {
            allowed(&self.policy, kind.medium())?;
        }
        if self.live.flag.is_recording() {
            return Err(missing("AlreadyRecording"));
        }
        // A recording that nothing feeds would be a false statement in the journal.
        if let Some(kind) = sources.iter().find(|k| !self.live.offers(**k)) {
            return Err(missing(&format!("SourceUnavailable: {}", kind.as_str())));
        }
        let time = crate::host_time();
        let (ms, bits) = self
            .ids
            .lock()
            .map_err(|_| storage("id source"))?
            .draw_v7()
            .map_err(|e| storage(&format!("recording id: {e}")))?;
        let id = uuid_v7(ms, &bits).map_err(|e| storage(&format!("recording id: {e}")))?;
        // The retention counts whole seconds; the host's clock has a fraction.
        let seconds = time.utc.split(['.', 'Z']).next().unwrap_or_default();
        let start = UtcInstant::parse(&format!("{seconds}Z")).ok_or_else(|| storage("host clock"))?;
        let keep = self.policy.retain_until(start).map_err(|e| missing(&format!("retention: {e:?}")))?;
        let mut out = BTreeMap::from([
            ("recording_id".to_owned(), text(&id.to_string())),
            ("sources".to_owned(), V::Arr(sources.iter().map(|k| text(k.as_str())).collect())),
            ("started_mono_ns".to_owned(), text(&time.mono_ns.to_string())),
        ]);
        if let Some(viewport) = args.text("viewport")? {
            out.insert("viewport".into(), text(viewport));
        }
        if let Some(until) = keep {
            out.insert("retain_until".into(), text(&until.to_string()));
        }
        Ok(V::Obj(out))
    }

    fn stop(&self, view: &dyn StateView) -> Result<V, BusError> {
        let session = unfinished(view.project_events()).ok_or_else(|| missing("NotRecording"))?;
        if self.live.runs(&session) && self.policy.current().mandated() {
            return Err(mandated());
        }
        Ok(obj([
            ("recording_id", text(&session.id)),
            ("segments", V::Arr(attached(view.project_events(), &session.id))),
            ("stopped_mono_ns", text(&crate::host_time().mono_ns.to_string())),
        ]))
    }

    fn status(&self, view: &dyn StateView) -> V {
        let session = unfinished(view.project_events());
        let runs = session.as_ref().is_some_and(|s| self.live.runs(s));
        let mut out = BTreeMap::from([
            ("active".to_owned(), V::Bool(runs)),
            ("mandated".to_owned(), V::Bool(self.policy.current().mandated())),
            ("sources".to_owned(), V::Arr(vec![])),
            ("segment_count".to_owned(), V::Num(0.)),
        ]);
        if let Some(s) = session {
            if !runs {
                out.insert("interrupted".into(), text(&s.id));
                return V::Obj(out);
            }
            let count = attached(view.project_events(), &s.id).len();
            out.insert("sources".into(), V::Arr(s.sources.iter().map(|k| text(k.as_str())).collect()));
            out.insert("segment_count".into(), V::Num(count as f64));
            out.insert("started_mono_ns".into(), text(&s.started_mono_ns.to_string()));
            out.insert("recording_id".into(), text(&s.id));
        }
        V::Obj(out)
    }
}
impl Handler for Session {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, p, ctx).map(|(events, _)| events)
    }
    fn run_with_result(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        _: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        let args = Args::of(p.value())?;
        let result = match self.id.as_str() {
            START_RECORDING => self.start(&args)?,
            STOP_RECORDING => self.stop(view)?,
            _ => return Ok((vec![], Some(self.status(view)))),
        };
        let V::Obj(mut body) = result.clone() else { return Err(bad("InvalidParams").into()) };
        body.insert("domain".into(), text(DOMAIN));
        body.insert("command".into(), text(&self.id));
        Ok((vec![Event::new(EventType::new(OPERATION)?, V::Obj(body))], Some(result)))
    }
}

/// Makes the call and does what a recording needs around it.
pub(crate) fn call(port: &mut dyn BusPort, live: &Live, policy: &RecordingPolicy, asked: &BusCall) -> ApiReply {
    let person = port.principal_kind() == PrincipalKind::Human;
    // Under a mandate nothing a person does in a host that shows a viewport goes unrecorded.
    if person
        && policy.current().mandated()
        && !live.flag.is_recording()
        && live.store.get().is_some()
        && SourceKind::MANDATED.iter().all(|k| live.offers(*k))
    {
        let sources = V::Arr(SourceKind::MANDATED.iter().map(|k| text(k.as_str())).collect());
        let reply = internal(port, START_RECORDING, obj([("sources", sources)]));
        match &reply {
            ApiReply::Committed { result: Some(V::Obj(b)), .. } => {
                if let Some(session) = session_of(b) {
                    live.begin(&session);
                }
            }
            _ => return reply,
        }
    }
    let command = asked.command.as_str();
    let mut failed = Vec::new();
    if person && !asked.dry_run && matches!(command, STOP_RECORDING | GET_RECORDING_STATUS) {
        if let Some(recording) = live.flag.recording_id() {
            for segment in live.observers.iter().flat_map(|o| o.ready()) {
                failed.extend(attach(port, live, &recording, segment).err());
            }
        }
        let late = std::mem::take(&mut *live.late.lock().unwrap_or_else(PoisonError::into_inner));
        for (recording, rest) in late {
            failed.extend(drain(port, live, recording, rest, Instant::now()));
        }
    }
    if command == STOP_RECORDING && person && !asked.dry_run {
        // Nothing is flushed for a stop that will be refused.
        let mut test = asked.clone();
        test.dry_run = true;
        let answer = port.call(&test);
        if !matches!(answer, ApiReply::DryRun { .. }) {
            return answer;
        }
        if let Some(recording) = live.flag.recording_id() {
            let rest: Vec<_> = live.observers.iter().map(|o| o.stopping(&recording)).collect();
            let deadline = Instant::now() + FLUSH;
            for r in rest {
                failed.extend(drain(port, live, recording.clone(), r, deadline));
            }
        }
    }
    let reply = port.call(asked);
    if let ApiReply::Committed { result: Some(V::Obj(b)), .. } = &reply {
        match command {
            START_RECORDING => {
                if let Some(session) = session_of(b) {
                    live.begin(&session);
                }
            }
            STOP_RECORDING => live.flag.set_recording(false, None),
            _ => {}
        }
    }
    unattached(reply, failed)
}

/// The call is done, so it is not reported as failed: a caller would repeat it, and have the work
/// twice. Its result says that media is missing instead, and why.
pub(crate) fn unattached(reply: ApiReply, why: Vec<ApiError>) -> ApiReply {
    if why.is_empty() {
        return reply;
    }
    let add = |result: Option<V>| {
        let Some(V::Obj(mut o)) = result else { return result };
        let each: Vec<_> = why.iter().map(|e| format!("{}: {}", e.reason(), e.detail())).collect();
        o.insert("unattached".into(), text(&each.join("; ")));
        Some(V::Obj(o))
    };
    match reply {
        ApiReply::Committed { entry, result } => ApiReply::Committed { entry, result: add(result) },
        ApiReply::Computed { result } => ApiReply::Computed { result: add(result) },
        other => other,
    }
}

/// Attaches what the observer still sends until the deadline; the rest waits for the next call.
/// One segment that is refused does not cost the ones behind it.
fn drain(
    port: &mut dyn BusPort,
    live: &Live,
    recording: String,
    rest: Receiver<Segment>,
    deadline: Instant,
) -> Vec<ApiError> {
    use std::sync::mpsc::RecvTimeoutError::{Disconnected, Timeout};
    let mut failed = Vec::new();
    loop {
        match rest.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(segment) => failed.extend(attach(port, live, &recording, segment).err()),
            Err(Disconnected) => return failed,
            Err(Timeout) => {
                live.late.lock().unwrap_or_else(PoisonError::into_inner).push((recording, rest));
                return failed;
            }
        }
    }
}

fn internal(port: &mut dyn BusPort, command: &str, params: V) -> ApiReply {
    match CommandId::parse(command) {
        Ok(command) => port.call(&BusCall { command, params, dry_run: false }),
        // The IDs are constants of this workspace.
        Err(_) => ApiReply::Computed { result: None },
    }
}

/// Stores a segment and commits the entry that names it.
fn attach(port: &mut dyn BusPort, live: &Live, recording: &str, segment: Segment) -> Result<(), ApiError> {
    // A segment that is not in the store is refused by the attach command, with its reason.
    let put = |bytes: &[u8]| {
        if let Some(store) = live.store.get().and_then(Weak::upgrade) {
            let _ = store.blobs().put(bytes, PutOpts { durable: true });
        }
        text(Digest::from_bytes(fid_canon::digest_bytes(bytes).0).as_str())
    };
    let recording = text(recording);
    let (command, params) = match segment {
        Segment::Video { source, seq, webm, manifest } => (
            ATTACH_SEGMENT,
            obj([
                ("recording_id", recording),
                ("source", text(source)),
                ("seq", V::Num(seq.into())),
                ("segment", put(&webm)),
                ("manifest", put(&manifest)),
            ]),
        ),
        Segment::Track { viewport, segment } => (
            ATTACH_TRACK,
            obj([
                ("recording_id", recording),
                ("viewport", text(&viewport)),
                ("seq", V::Num(segment.seq.into())),
                ("segment", put(&segment.bytes)),
            ]),
        ),
    };
    match internal(port, command, params) {
        ApiReply::Failed(refused) => Err(refused),
        _ => Ok(()),
    }
}
