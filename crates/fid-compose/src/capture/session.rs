//! Recordings (`VIZ.CAPTURE.REC.SESSION`): `capture.start_recording@1`, `capture.stop_recording@1`
//! and `capture.get_recording_status@1`.
//!
//! A recording belongs to the process that started it: its observers, its clock and its policy are
//! that process's. When the process ends without a stop, the recording is over, and the journal has
//! a start entry without a stop entry. Another process never goes on with it. It reports it as
//! interrupted, and it may still be stopped, which lists what had been attached.
//!
//! What must happen around the commands (observers, the Activity Log flag, storing segments) is done
//! by [`call`], on the port that made the call and only after the entry is committed, so a refused or
//! dry call changes nothing.
use super::{allowed, bad, missing, storage, Args, DOMAIN, MAX_MANIFEST, OPERATION};
use crate::sources::ProjectParts;
use fid_bus::port::to_api_error;
use fid_bus::{
    error::{BusError, Detail, PolicyReason},
    handler::{Event, EventType, Handler, HandlerCtx, HandlerError, StateView, ValidParams},
    principal::Principal,
};
use fid_bus_api::{ApiError, ApiReply, ApiStage, BusCall, BusPort};
use fid_canon::CValue as V;
use fid_capture::rec::{
    policy::{RecordingPolicy, UtcInstant},
    session::{
        note_lost, LostList, RecordingSession, RecordingSign, Segment, SegmentReceiver, SegmentSender, SessionObserver,
        Sight, SourceKind, StartedBy, FLUSH,
    },
};
use fid_capture::track::sample;
use fid_capture_video::encode::MAX_SEGMENT_BYTES;
use fid_geo_cmd::scan_def::{obj, text};
use fid_inbox::EntrySource;
use fid_journal::{stream::RecordingFlag, Field};
use fid_project::uuid_v7;
use fid_project_cmd::SharedSource;
use fid_store::{cas::PutOpts, Store};
use fid_types::{CommandId, Digest, PrincipalKind};
use fid_view_defs::capture::{
    ATTACH_SEGMENT, ATTACH_TRACK, EXPORT_MEDIA, GET_RECORDING_STATUS, RENDER_ANIMATION, START_RECORDING,
    STOP_RECORDING, TAKE_SCREENSHOT,
};
/// Commands whose result may say `unattached`.
const SAYS_MISSING: [&str; 6] =
    [START_RECORDING, STOP_RECORDING, GET_RECORDING_STATUS, TAKE_SCREENSHOT, RENDER_ANIMATION, EXPORT_MEDIA];
use std::{
    collections::BTreeMap,
    fmt,
    sync::atomic::{AtomicBool, Ordering},
    sync::{Arc, Mutex, OnceLock, PoisonError, Weak},
    time::{Duration, Instant},
};

/// What an observer sends for a recording, until it is done.
struct Feed {
    recording: String,
    source: SourceKind,
    segments: SegmentReceiver,
}
/// A segment that is not in the journal yet, and why not. It is tried again at every call.
struct Held {
    recording: String,
    segment: Segment,
    why: String,
    /// Not tried again before this, except when the recording is stopped or asked about.
    again: Instant,
}
/// Storing a large segment takes time, so a full disk is not tried with every call.
const RETRY: Duration = Duration::from_secs(2);
/// Most bytes of segments that wait in memory. On a full disk a recording cannot be kept for long.
const MAX_HELD_BYTES: usize = 256 << 20;

/// What the host keeps for the recording of its project: shared by the bus, the handlers and the
/// port, and never part of a result.
#[derive(Clone, Default)]
pub struct Live {
    /// Read by the router: while it is set, R0 and R1 calls go to the Activity Log.
    pub(crate) flag: Arc<RecordingFlag>,
    observers: Vec<Arc<dyn SessionObserver>>,
    sign: Option<Arc<dyn RecordingSign>>,
    store: Arc<OnceLock<Weak<Store>>>,
    /// Of the running recording, and of those before it whose observers were not done in time.
    feeds: Arc<Mutex<Vec<Feed>>>,
    held: Arc<Mutex<Vec<Held>>>,
    /// The recording that runs in this process, from the entry of its start to that of its stop.
    session: Arc<Mutex<Option<RecordingSession>>>,
    /// The recording whose observers have been told to stop. They are told once. While its stop entry
    /// is not written it is neither active nor over.
    stopping: Arc<Mutex<Option<String>>>,
    lost: LostList,
    /// What is attached to the running recording. Its entries may be on another branch than the call that
    /// stops it.
    attached: Arc<Mutex<Vec<V>>>,
    /// The segment that the program is attaching. Nothing else is taken, whoever calls.
    attaching: Arc<Mutex<Option<V>>>,
    /// Whether its sign was seen.
    sight: Arc<Mutex<Sight>>,
    /// Set while the policy starts one by itself.
    mandating: Arc<AtomicBool>,
    /// What a process before this one left without a stop. Read once, because nobody else writes while this one can.
    /// One that only reads takes a recording that runs in another process for one that was left.
    past: Arc<Mutex<Past>>,
}
/// Entries of recordings from the whole journal, whatever branch they are on.
pub(super) type Entries = Vec<(String, BTreeMap<String, V>)>;
#[derive(Default)]
enum Past {
    #[default]
    NotRead,
    /// The recording and its entries.
    Interrupted(RecordingSession, Entries),
    Nothing,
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
    pub(crate) fn show_with(&mut self, sign: Arc<dyn RecordingSign>) {
        self.sign = Some(sign);
    }
    /// Why no pictures may be recorded now, whoever asks for them.
    fn unseen(&self) -> Option<String> {
        match &self.sign {
            None => Some("this program cannot show that it records".to_owned()),
            Some(sign) => sign.seen().hidden,
        }
    }
    fn show(&self, session: Option<&RecordingSession>) {
        if let Some(sign) = &self.sign {
            sign.show(session);
        }
    }
    /// Makes the program's own call that attaches a segment, for whoever records or renders.
    pub(crate) fn attach_with(&self, port: &mut dyn BusPort, call: &BusCall) -> ApiReply {
        let segment = if let V::Obj(b) = &call.params { b.get("segment").cloned() } else { None };
        *locked(&self.attaching) = segment;
        let reply = port.call(call);
        *locked(&self.attaching) = None;
        reply
    }
    /// Whether the program itself stored this segment just now.
    pub(super) fn made(&self, segment: Option<&V>) -> bool {
        segment.is_some() && locked(&self.attaching).as_ref() == segment
    }
    fn offers(&self, kind: SourceKind) -> bool {
        self.observers.iter().any(|o| o.source() == kind)
    }
    fn runs(&self, session: &RecordingSession) -> bool {
        self.flag.recording_id().as_deref() == Some(&session.id)
    }
    fn begin(&self, session: &RecordingSession) {
        self.flag.set_recording(true, Some(&session.id));
        *locked(&self.session) = Some(session.clone());
        locked(&self.attached).clear();
        *locked(&self.sight) = Sight::of(self.sign.as_ref());
        // Only the last recording is reported as interrupted.
        *locked(&self.past) = Past::Nothing;
        self.show(Some(session));
        for o in self.observers.iter().filter(|o| session.sources.contains(&o.source())) {
            let (out, segments) = SegmentSender::new(&session.id, &self.lost, &locked(&self.sight));
            locked(&self.feeds).push(Feed { recording: session.id.clone(), source: o.source(), segments });
            o.started(session, out);
        }
    }
    /// The observers of the sources that the running recording has.
    fn taking_part(&self) -> impl Iterator<Item = &Arc<dyn SessionObserver>> {
        let sources = locked(&self.session).as_ref().map(|s| s.sources.clone()).unwrap_or_default();
        self.observers.iter().filter(move |o| sources.contains(&o.source()))
    }
    fn stops(&self, recording: &str) -> bool {
        locked(&self.stopping).as_deref() == Some(recording)
    }
}

/// The bodies of the entries that belong to recordings, from the entries of all branches.
pub(super) fn recorded(entries: &dyn EntrySource) -> Result<Entries, BusError> {
    let mut out = Vec::new();
    entries.visit(&mut |entry| {
        let Some(V::Arr(events)) = entry.payload.values.get(&Field::Events) else { return Ok(()) };
        for event in events {
            let V::Obj(event) = event else { continue };
            let Some(V::Obj(body)) = event.get("body") else { continue };
            let args = Args(body);
            let get = |key: &str| args.text(key).ok().flatten();
            if get("domain") != Some(DOMAIN) {
                continue;
            }
            if let Some(command @ (START_RECORDING | STOP_RECORDING | ATTACH_SEGMENT | ATTACH_TRACK)) = get("command") {
                out.push((command.to_owned(), body.clone()));
            }
        }
        Ok(())
    })?;
    Ok(out)
}

/// The last recording whose start entry has no stop entry on any branch.
fn unfinished(entries: &Entries) -> Option<RecordingSession> {
    let mut found: Option<RecordingSession> = None;
    for (command, body) in entries {
        match command.as_str() {
            START_RECORDING => found = session_of(body),
            STOP_RECORDING => {
                let id = Args(body).text("recording_id").ok().flatten();
                found = found.filter(|s| Some(s.id.as_str()) != id);
            }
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
        // Entries from before this was written are of persons, the only ones who could start one.
        started_by: StartedBy::parse(args.text("started_by").ok()?.unwrap_or("person"), args.text("assistant").ok()?)?,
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
fn attached(entries: &Entries, recording: &str) -> Vec<V> {
    let of = |b: &BTreeMap<String, V>| Args(b).text("recording_id").ok().flatten() == Some(recording);
    let all = entries.iter().filter(|(c, b)| matches!(c.as_str(), ATTACH_SEGMENT | ATTACH_TRACK) && of(b));
    all.filter_map(|(_, b)| b.get("segment").cloned()).collect()
}

/// What a recording without a stop entry does not have. How much was recorded after the last segment
/// is nowhere written, so this says where the record of each viewport ends and not how much is gone.
fn missing_of(entries: &Entries, session: &RecordingSession) -> String {
    let mut last: BTreeMap<(SourceKind, &str), u32> = BTreeMap::new();
    for (command, b) in entries {
        let args = Args(b);
        let get = |k: &str| args.text(k).ok().flatten();
        if get("recording_id") != Some(&session.id) {
            continue;
        }
        let key = match (command.as_str(), get("source")) {
            (ATTACH_TRACK, _) => (SourceKind::ViewTrack, get("viewport").unwrap_or_default()),
            (ATTACH_SEGMENT, Some("viewport")) => (SourceKind::ViewportVideo, ""),
            (ATTACH_SEGMENT, Some("window")) => (SourceKind::WindowVideo, ""),
            _ => continue,
        };
        let seq = args.size("seq").unwrap_or(0);
        last.entry(key).and_modify(|n| *n = seq.max(*n)).or_insert(seq);
    }
    let mut out: Vec<_> = last
        .iter()
        .map(|((kind, viewport), n)| {
            let space = if viewport.is_empty() { "" } else { " " };
            format!("{}{space}{viewport}: nothing after segment {n}", kind.as_str())
        })
        .collect();
    let none = session.sources.iter().filter(|k| !last.keys().any(|(kind, _)| kind == *k));
    out.extend(none.map(|k| format!("{}: no segment", k.as_str())));
    out.join("; ")
}

fn mandated() -> BusError {
    BusError::Policy(PolicyReason::ClassForbidden, Detail::new("PolicyMandated: capture.recording = mandated"))
}

pub(super) struct Session {
    id: String,
    policy: RecordingPolicy,
    live: Live,
    ids: SharedSource,
    entries: Arc<dyn EntrySource>,
}
impl Session {
    pub(super) fn new(parts: &ProjectParts, id: String) -> Self {
        let live = parts.free.live.clone();
        if let Some(scan) = &parts.scan {
            // The first project of a host is the one its user opened.
            let _ = live.store.set(Arc::downgrade(scan.store()));
        }
        Self {
            id,
            policy: parts.free.capture_policy,
            live,
            ids: Arc::clone(&parts.ids),
            entries: Arc::clone(&parts.entries),
        }
    }

    /// The recording that runs here with its segments, on whatever branch it was started.
    fn running(&self) -> Option<(RecordingSession, Vec<V>)> {
        let session = locked(&self.live.session).clone().filter(|s| self.live.runs(s))?;
        Some((session, locked(&self.live.attached).clone()))
    }
    /// The last recording of a process before this one, if it was never stopped, and its entries.
    fn interrupted(&self) -> Result<Option<(RecordingSession, Entries)>, BusError> {
        let mut past = locked(&self.live.past);
        if matches!(*past, Past::NotRead) {
            let entries = recorded(self.entries.as_ref())?;
            *past = match unfinished(&entries) {
                Some(session) => Past::Interrupted(session, entries),
                None => Past::Nothing,
            };
        }
        Ok(match &*past {
            Past::Interrupted(session, entries) => Some((session.clone(), entries.clone())),
            _ => None,
        })
    }

    fn start(&self, args: &Args, by: StartedBy) -> Result<V, BusError> {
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
            let waits = self.live.flag.recording_id().is_some_and(|id| self.live.stops(&id));
            let why = if waits {
                "AlreadyRecording: the last recording waits to be stopped again"
            } else {
                "AlreadyRecording"
            };
            return Err(missing(why));
        }
        // A recording that nothing feeds would be a false statement in the journal.
        if let Some(kind) = sources.iter().find(|k| !self.live.offers(**k)) {
            return Err(missing(&format!("SourceUnavailable: {}", kind.as_str())));
        }
        // Whoever starts it, whoever sits at the computer has to see that pictures are taken.
        if let Some(kind) = sources.iter().find(|k| k.is_picture()) {
            if let Some(why) = self.live.unseen() {
                return Err(missing(&format!("NoRecordingSign: {} is not recorded: {why}", kind.as_str())));
            }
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
            ("started_by".to_owned(), text(by.kind())),
        ]);
        if let Some(name) = by.name() {
            out.insert("assistant".into(), text(name));
        }
        if let Some(viewport) = args.text("viewport")? {
            out.insert("viewport".into(), text(viewport));
        }
        if let Some(until) = keep {
            out.insert("retain_until".into(), text(&until.to_string()));
        }
        Ok(V::Obj(out))
    }

    fn stop(&self) -> Result<V, BusError> {
        let (session, segments) = match self.running() {
            // What the policy started. What a person started beside it can be stopped.
            Some((s, _)) if s.started_by == StartedBy::Policy && self.policy.current().mandated() => {
                return Err(mandated());
            }
            Some(running) => running,
            None => {
                let (session, entries) = self.interrupted()?.ok_or_else(|| missing("NotRecording"))?;
                let segments = attached(&entries, &session.id);
                (session, segments)
            }
        };
        let mut out = BTreeMap::from([
            ("recording_id".to_owned(), text(&session.id)),
            ("segments".to_owned(), V::Arr(segments)),
            ("stopped_mono_ns".to_owned(), text(&crate::host_time().mono_ns.to_string())),
        ]);
        // What the entry does not list as missing, nobody can find out later.
        let lost = locked(&self.live.lost);
        let missing = lost
            .named
            .iter()
            .filter(|l| l.recording == session.id)
            .map(|l| obj([("source", text(&l.source)), ("seq", V::Num(l.seq.into())), ("why", text(&l.why))]));
        let missing: Vec<_> = missing.collect();
        if !missing.is_empty() {
            out.insert("missing".into(), V::Arr(missing));
        }
        let total = lost.total_of(&session.id);
        if total > 0 {
            out.insert("missing_total".into(), V::Num(total.min(u32::MAX.into()) as f64));
        }
        let feeds = locked(&self.live.feeds);
        let unfinished = feeds.iter().filter(|f| f.recording == session.id).map(|f| text(f.source.as_str()));
        let unfinished: Vec<_> = unfinished.collect();
        if !unfinished.is_empty() {
            out.insert("unfinished".into(), V::Arr(unfinished));
        }
        Ok(V::Obj(out))
    }

    /// Why what the policy mandates is not recorded in a host that could record it.
    fn not_mandated(&self) -> Option<String> {
        let could = self.policy.current().mandated() && SourceKind::MANDATED.iter().all(|k| self.live.offers(*k));
        could.then(|| self.live.unseen()).flatten()
    }
    fn status(&self) -> Result<V, BusError> {
        let running = self.running();
        let stops = running.as_ref().is_some_and(|(s, _)| self.live.stops(&s.id));
        let mut out = BTreeMap::from([
            ("active".to_owned(), V::Bool(running.is_some() && !stops)),
            ("mandated".to_owned(), V::Bool(self.policy.current().mandated())),
            ("sources".to_owned(), V::Arr(vec![])),
            ("segment_count".to_owned(), V::Num(0.)),
        ]);
        let by = |out: &mut BTreeMap<String, V>, s: &RecordingSession| {
            out.insert("started_by".into(), text(s.started_by.kind()));
            if let Some(name) = s.started_by.name() {
                out.insert("assistant".into(), text(name));
            }
        };
        if let Some((s, segments)) = running {
            if stops {
                out.insert("stopping".into(), V::Bool(true));
            }
            out.insert("sources".into(), V::Arr(s.sources.iter().map(|k| text(k.as_str())).collect()));
            out.insert("segment_count".into(), V::Num(segments.len() as f64));
            out.insert("started_mono_ns".into(), text(&s.started_mono_ns.to_string()));
            out.insert("recording_id".into(), text(&s.id));
            by(&mut out, &s);
        } else if let Some(why) = self.not_mandated() {
            out.insert("not_recorded".into(), text(&why));
        }
        if out.contains_key("recording_id") || out.contains_key("not_recorded") {
            return Ok(V::Obj(out));
        }
        if let Some((s, entries)) = self.interrupted()? {
            out.insert("interrupted".into(), text(&s.id));
            out.insert("segment_count".into(), V::Num(attached(&entries, &s.id).len() as f64));
            out.insert("unattached".into(), text(&missing_of(&entries, &s)));
            by(&mut out, &s);
        }
        Ok(V::Obj(out))
    }
}
impl Session {
    /// The bus makes a request of what an assistant or a script asks for. This does not rely on that.
    fn starter(&self, principal: &Principal) -> Result<StartedBy, BusError> {
        match principal.kind() {
            PrincipalKind::Human if self.live.mandating.load(Ordering::SeqCst) => Ok(StartedBy::Policy),
            PrincipalKind::Human => Ok(StartedBy::Person),
            _ => Err(BusError::Policy(
                PolicyReason::ClassForbidden,
                Detail::new("only a person starts and stops a recording"),
            )),
        }
    }
}
impl Handler for Session {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, p, ctx).map(|(events, _)| events)
    }
    fn run_with_result(
        &self,
        _: &dyn StateView,
        p: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        let args = Args::of(p.value())?;
        let result = match self.id.as_str() {
            START_RECORDING => self.start(&args, self.starter(ctx.principal())?)?,
            STOP_RECORDING => {
                self.starter(ctx.principal())?;
                self.stop()?
            }
            _ => return Ok((vec![], Some(self.status()?))),
        };
        let V::Obj(mut body) = result.clone() else { return Err(bad("InvalidParams").into()) };
        body.insert("domain".into(), text(DOMAIN));
        body.insert("command".into(), text(&self.id));
        Ok((vec![Event::new(EventType::new(OPERATION)?, V::Obj(body))], Some(result)))
    }
}

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts what the policy mandates, or says why it cannot be recorded.
pub(crate) fn mandate(port: &mut dyn BusPort, live: &Live, policy: &RecordingPolicy) -> Option<ApiReply> {
    // Under a mandate nothing that a person does to a project in a host that shows a viewport goes unrecorded.
    if port.principal_kind() == PrincipalKind::Human
        && policy.current().mandated()
        && !live.flag.is_recording()
        && live.store.get().is_some()
        && SourceKind::MANDATED.iter().all(|k| live.offers(*k))
    {
        let sources = V::Arr(SourceKind::MANDATED.iter().map(|k| text(k.as_str())).collect());
        live.mandating.store(true, Ordering::SeqCst);
        let reply = internal(port, START_RECORDING, obj([("sources", sources)]));
        live.mandating.store(false, Ordering::SeqCst);
        match &reply {
            ApiReply::Committed { result: Some(V::Obj(b)), .. } => {
                if let Some(session) = session_of(b) {
                    live.begin(&session);
                }
            }
            _ => return Some(reply),
        }
    }
    None
}

/// Makes the call and does what a recording needs around it.
pub(crate) fn call(port: &mut dyn BusPort, live: &Live, policy: &RecordingPolicy, asked: &BusCall) -> ApiReply {
    // Only a person starts and stops a recording, and its segments are attached for that person.
    if port.principal_kind() != PrincipalKind::Human {
        return port.call(asked);
    }
    let command = asked.command.as_str();
    // Whoever meets the refusal can still ask what the matter is: the status says why nothing is recorded.
    if let Some(refused) = mandate(port, live, policy).filter(|_| command != GET_RECORDING_STATUS) {
        return refused;
    }
    // With every call, so that a crash costs no more than what was finished since the last one.
    if !asked.dry_run {
        live.take(Instant::now());
        live.settle(port, matches!(command, STOP_RECORDING | GET_RECORDING_STATUS));
    }
    if command == STOP_RECORDING && !asked.dry_run {
        // Nothing is flushed for a stop that will be refused.
        let mut test = asked.clone();
        test.dry_run = true;
        let answer = port.call(&test);
        if !matches!(answer, ApiReply::DryRun { .. }) {
            return live.report(answer);
        }
        if let Some(recording) = live.flag.recording_id() {
            let told = locked(&live.stopping).replace(recording.clone());
            if told.as_ref() != Some(&recording) {
                locked(&live.sight).end();
                live.taking_part().for_each(|o| o.stopping(&recording));
            }
            live.take(Instant::now() + FLUSH);
            live.settle(port, true);
            // The entry of the stop would meet the same full disk. A commit that fails half way
            // closes the bus for good, and with it the way to keep these segments.
            if locked(&live.held).iter().any(|h| h.recording == recording) {
                let wait = missing("StopWaits: segments of the recording cannot be stored yet; stop again after that");
                return match to_api_error(&wait, ApiStage::Handler) {
                    Ok(e) => live.report(ApiReply::Failed(e)),
                    Err(_) => port.call(asked),
                };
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
            STOP_RECORDING => {
                live.flag.set_recording(false, None);
                live.show(None);
                *locked(&live.session) = None;
                *locked(&live.stopping) = None;
                *locked(&live.past) = Past::Nothing;
            }
            _ => {}
        }
    }
    // Only the capture commands have a place for it in their answers.
    if asked.dry_run || !SAYS_MISSING.contains(&command) {
        return reply;
    }
    live.report(reply)
}

impl Live {
    /// Takes what the observers have finished until the deadline, or until all are done.
    fn take(&self, deadline: Instant) {
        use std::sync::mpsc::RecvTimeoutError::{Disconnected, Timeout};
        let mut feeds = std::mem::take(&mut *locked(&self.feeds));
        feeds.retain(|feed| loop {
            match feed.segments.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(segment) => self.hold(&feed.recording, segment),
                Err(Disconnected) => return false,
                Err(Timeout) => return true,
            }
        });
        locked(&self.feeds).append(&mut feeds);
    }

    fn hold(&self, recording: &str, segment: Segment) {
        let mut held = locked(&self.held);
        let bytes: usize = held.iter().map(|h| h.segment.bytes()).sum();
        if bytes + segment.bytes() > MAX_HELD_BYTES {
            note_lost(&self.lost, recording, &segment, "too much is waiting to be stored");
            return;
        }
        held.push(Held {
            recording: recording.to_owned(),
            segment,
            why: "not tried yet".into(),
            again: Instant::now(),
        });
    }

    /// Stores and attaches what is held, in order. What fails for a reason that may pass is kept.
    fn settle(&self, port: &mut dyn BusPort, now: bool) {
        // Taken out first: a lock in the head of the loop would be held through its body.
        let waiting = std::mem::take(&mut *locked(&self.held));
        for mut h in waiting {
            if !now && Instant::now() < h.again {
                locked(&self.held).push(h);
                continue;
            }
            match attach(port, self, &h.recording, &h.segment) {
                Ok(()) => {}
                Err(Refused::Segment(why)) => {
                    note_lost(&self.lost, &h.recording, &h.segment, &why);
                }
                Err(Refused::Now(why)) => {
                    h.why = why;
                    h.again = Instant::now() + RETRY;
                    locked(&self.held).push(h);
                }
            }
        }
    }

    /// Adds to the answer what is not in the journal, each with its recording. A loss is said again
    /// until its recording is over, whose stop entry lists it, and then once more.
    fn report(&self, reply: ApiReply) -> ApiReply {
        let running = self.flag.recording_id();
        let said = !matches!(reply, ApiReply::Failed(_));
        let mut why: Vec<String> = Vec::new();
        let mut lost = locked(&self.lost);
        // More than are named: how many there are in all.
        for (recording, total) in &lost.total {
            let named = lost.named.iter().filter(|l| l.recording == *recording).count() as u64;
            if *total > named {
                why.push(format!(
                    "recording {recording}: {total} segments are lost in all, of which {named} are named"
                ));
            }
        }
        lost.named.retain(|l| {
            why.push(format!("recording {}: {} segment {} is lost: {}", l.recording, l.source, l.seq, l.why));
            !said || running.as_ref() == Some(&l.recording)
        });
        lost.total.retain(|recording, _| !said || running.as_ref() == Some(recording));
        drop(lost);
        why.extend(locked(&self.held).iter().map(|h| {
            let (source, seq) = (h.segment.source(), h.segment.seq());
            format!("recording {}: {source} segment {seq} waits: {}", h.recording, h.why)
        }));
        let late = |f: &&Feed| running.as_ref() != Some(&f.recording) || self.stops(&f.recording);
        why.extend(locked(&self.feeds).iter().filter(late).map(|f| {
            let source = f.source.as_str();
            format!("recording {}: {source} has not finished; the rest is lost if the program ends now", f.recording)
        }));
        unattached(reply, &why)
    }
}

/// Says in the answer that media is missing, and why. A call whose entry is committed is not reported
/// as failed for that: a caller would repeat it, and have the work twice.
pub(crate) fn unattached(reply: ApiReply, why: &[String]) -> ApiReply {
    if why.is_empty() {
        return reply;
    }
    let why = why.join("; ");
    let add = |result: Option<V>| {
        let Some(V::Obj(mut o)) = result else { return result };
        o.insert("unattached".into(), text(&why));
        Some(V::Obj(o))
    };
    match reply {
        ApiReply::Committed { entry, result } => ApiReply::Committed { entry, result: add(result) },
        ApiReply::Computed { result } => ApiReply::Computed { result: add(result) },
        ApiReply::Failed(e) => {
            let detail = Detail::new(&format!("{} (not attached: {why})", e.detail()));
            let named = ApiError::new(e.code(), e.reason(), detail.as_untrusted_str(), e.stage());
            ApiReply::Failed(named.unwrap_or(e))
        }
        other => other,
    }
}

fn internal(port: &mut dyn BusPort, command: &str, params: V) -> ApiReply {
    match CommandId::parse(command) {
        Ok(command) => port.call(&BusCall { command, params, dry_run: false }),
        // The IDs are constants of this workspace.
        Err(_) => ApiReply::Computed { result: None },
    }
}

enum Refused {
    /// Because of what the segment is. Trying again cannot help.
    Segment(String),
    /// Because of the disk, the lock or the like.
    Now(String),
}

/// Stores a segment and commits the entry that names it.
fn attach(port: &mut dyn BusPort, live: &Live, recording: &str, segment: &Segment) -> Result<(), Refused> {
    let store = live.store.get().and_then(Weak::upgrade).ok_or_else(|| Refused::Now("no project is open".into()))?;
    let put = |bytes: &[u8]| match store.blobs().put(bytes, PutOpts { durable: true }) {
        Ok(_) => Ok(text(Digest::from_bytes(fid_canon::digest_bytes(bytes).0).as_str())),
        Err(e) => Err(Refused::Now(format!("it cannot be stored: {e}"))),
    };
    // What could never be read back is refused before it takes room on the disk.
    let fits = match segment {
        Segment::Video { webm, manifest, .. } => {
            webm.len() as u64 <= MAX_SEGMENT_BYTES && manifest.len() as u64 <= MAX_MANIFEST
        }
        Segment::Track { segment, .. } => segment.bytes.len() <= sample::MAX_SEGMENT_BYTES,
    };
    if !fits {
        return Err(Refused::Segment("it is too large".into()));
    }
    let recording = text(recording);
    let recorded = recording.clone();
    let (command, params) = match segment {
        Segment::Video { source, seq, webm, manifest } => (
            ATTACH_SEGMENT,
            obj([
                ("recording_id", recording),
                ("source", text(source)),
                ("seq", V::Num((*seq).into())),
                ("segment", put(webm)?),
                ("manifest", put(manifest)?),
            ]),
        ),
        Segment::Track { viewport, segment } => (
            ATTACH_TRACK,
            obj([
                ("recording_id", recording),
                ("viewport", text(viewport)),
                ("seq", V::Num(segment.seq.into())),
                ("segment", put(&segment.bytes)?),
            ]),
        ),
    };
    let reply = match CommandId::parse(command) {
        Ok(command) => live.attach_with(port, &BusCall { command, params, dry_run: false }),
        // The IDs are constants of this workspace.
        Err(_) => ApiReply::Computed { result: None },
    };
    match reply {
        // It is stored, so a handler that refuses it refuses what it is.
        ApiReply::Failed(e) if e.stage() == ApiStage::Handler && matches!(e.code(), "validation" | "precondition") => {
            Err(Refused::Segment(e.detail().to_owned()))
        }
        ApiReply::Failed(e) => Err(Refused::Now(format!("{}: {}", e.reason(), e.detail()))),
        reply => {
            let digest = match &reply {
                ApiReply::Committed { result: Some(V::Obj(b)), .. } => b.get("segment").cloned(),
                _ => None,
            };
            let runs = live.flag.recording_id();
            if runs.is_some_and(|id| text(&id) == recorded) {
                locked(&live.attached).extend(digest);
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
    use super::*;
    use fid_journal::VerifiedEntry;

    /// A journal without entries of recordings.
    struct Empty;
    impl EntrySource for Empty {
        fn visit(&self, _: &mut dyn FnMut(VerifiedEntry) -> Result<(), BusError>) -> Result<(), BusError> {
            Ok(())
        }
    }
    fn handler(live: &Live, id: &str) -> Session {
        Session {
            id: id.into(),
            policy: crate::capture::default_policy(),
            live: live.clone(),
            ids: Arc::new(Mutex::new(fid_project::id::SystemSource)),
            entries: Arc::new(Empty),
        }
    }
    /// An assistant has a branch of its own, so it finds no entry of a recording that a person started on `main`. It
    /// still sees it, a person stops it from any branch, and every kind of starter is named.
    #[test]
    fn a_recording_is_stopped_from_another_branch() {
        for by in [StartedBy::assistant(Some("Bot")), StartedBy::Person] {
            let live = Live::default();
            let handler = handler(&live, STOP_RECORDING);
            assert!(handler.stop().is_err(), "nothing runs");
            live.begin(&RecordingSession {
                id: "r".into(),
                started_by: by.clone(),
                sources: vec![SourceKind::ViewTrack],
                viewport: None,
                started_mono_ns: 1,
                retain_until: None,
            });
            locked(&live.attached).push(text("sha256:1"));
            let V::Obj(status) = handler.status().unwrap() else { panic!() };
            assert_eq!((&status["active"], &status["started_by"]), (&V::Bool(true), &text(by.kind())));
            assert_eq!(status.get("assistant"), by.name().map(text).as_ref());
            assert_eq!(status["segment_count"], V::Num(1.));
            let V::Obj(stopped) = handler.stop().unwrap() else { panic!() };
            let one = V::Arr(vec![text("sha256:1")]);
            assert_eq!((&stopped["recording_id"], &stopped["segments"]), (&text("r"), &one));
        }
    }
}
