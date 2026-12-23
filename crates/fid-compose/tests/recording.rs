//! `VIZ.CAPTURE.REC.SESSION` on a real project, with observers of this test: AC-1 to AC-5, and the
//! attachment of view-track segments (`VIZ.CAPTURE.TRACK.SAMPLE` AC-1, `VIZ.CAPTURE.VIDEO.VERIFY`).
//! AC-6 is `net_guard_suite`, which runs every command of the composition without a network.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod common;
use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_capture::rec::policy::{Permission, Policy, Recording, RecordingPolicy};
use fid_capture::rec::session::{
    RecordingSession, RecordingSign, Seen, Segment, SegmentSender, SessionObserver, SourceKind, StartedBy, FEED,
};
use fid_capture::track::sample::{Sampler, INTERVAL_NS};
use fid_capture_video::encode::{EncodeParams, Preset, TimedFrame};
use fid_capture_video::pipe::{Finished, FrameMeta, PushError, SegmentWriter, Sink, Source, StopReason, VideoPipeline};
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_geo_cmd::scan_def::text;
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::path::Path;
use std::sync::{Arc, Mutex};

const START: &str = "capture.start_recording@1";
const STOP: &str = "capture.stop_recording@1";
const STATUS: &str = "capture.get_recording_status@1";
const READ: &str = "project.list_elements@1";

/// Notes what it is told. As a view track it samples `keyframes` states when the recording stops.
struct Fake {
    kind: SourceKind,
    told: Mutex<Vec<String>>,
    keyframes: u64,
    out: Mutex<Option<SegmentSender>>,
}
impl Fake {
    fn new(kind: SourceKind, keyframes: u64) -> Arc<Self> {
        Arc::new(Self { kind, told: Mutex::default(), keyframes, out: Mutex::default() })
    }
    fn told(&self) -> Vec<String> {
        self.told.lock().unwrap().iter().map(|t| t.split(' ').next().unwrap().to_owned()).collect()
    }
}
impl SessionObserver for Fake {
    fn source(&self) -> SourceKind {
        self.kind
    }
    fn started(&self, session: &RecordingSession, out: SegmentSender) {
        self.told.lock().unwrap().push(format!("started {}", session.id));
        *self.out.lock().unwrap() = Some(out);
    }
    fn stopping(&self, recording: &str) {
        self.told.lock().unwrap().push(format!("stopping {recording}"));
        let out = self.out.lock().unwrap().take().unwrap();
        let mut sampler = Sampler::new(recording.into(), "main".into(), 0);
        let mut segments = vec![];
        for i in 0..self.keyframes {
            let view = fid_view::state::default_view_state(640, 480);
            segments.extend(sampler.sample(i * INTERVAL_NS, &view).unwrap());
        }
        segments.extend(sampler.finish().unwrap());
        for segment in segments {
            assert!(out.send(Segment::Track { viewport: "main".into(), segment }));
        }
    }
}

/// The sign of a host with windows. Notes what it was told to show.
#[derive(Default)]
struct Sign {
    seen: Mutex<Seen>,
    shown: Mutex<Vec<Option<StartedBy>>>,
}
impl Sign {
    fn hide(&self, why: &str) {
        let mut seen = self.seen.lock().unwrap();
        *seen = Seen { hidden: Some(why.into()), lapses: seen.lapses + 1 };
    }
    fn back(&self) {
        self.seen.lock().unwrap().hidden = None;
    }
}
impl RecordingSign for Sign {
    fn seen(&self) -> Seen {
        self.seen.lock().unwrap().clone()
    }
    fn show(&self, session: Option<&RecordingSession>) {
        self.shown.lock().unwrap().push(session.map(|s| s.started_by.clone()));
    }
}
fn policy(recording: Recording) -> RecordingPolicy {
    RecordingPolicy::from_policy(Policy {
        recording: Some(recording),
        window_capture: Some(Permission::Allowed),
        screenshots: Some(Permission::Allowed),
        retention_days: Some(30),
    })
}
fn session(base: &Path, kind: PortKind, person: bool, rule: Recording, observers: &[Arc<Fake>]) -> Track {
    signed(base, kind, person, rule, observers, Some(Arc::default()))
}
fn signed(
    base: &Path,
    kind: PortKind,
    person: bool,
    rule: Recording,
    observers: &[Arc<Fake>],
    sign: Option<Arc<Sign>>,
) -> Track {
    let mut composition = Composition::workspace().unwrap().with_capture_policy(policy(rule));
    if let Some(sign) = sign {
        composition = composition.with_recording_sign(sign);
    }
    for o in observers {
        composition = composition.with_recording_observer(o.clone());
    }
    let who = if person { confirming_host() } else { plain_host() };
    let roots = roots("work", "export", base);
    let mut h = match kind {
        PortKind::Mcp => InProcessHost::with_agent(who, "claude", roots, composition).unwrap(),
        _ => InProcessHost::with_host(who, kind, roots, composition).unwrap(),
    };
    if person {
        h.confirm_human().unwrap();
    }
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}
fn sources(names: &[&str]) -> V {
    obj(&[("sources", V::Arr(names.iter().map(|n| text(n)).collect()))])
}
fn result(e: Envelope) -> std::collections::BTreeMap<String, V> {
    let Some(V::Obj(r)) = e.result.clone() else { panic!("{e:?}") };
    r
}
fn commands(dir: &Path) -> Vec<String> {
    journal_headers(dir).iter().filter_map(|h| text_at(h, &["command", "id"])).collect()
}
/// Lines of the Activity Log.
fn activity(dir: &Path) -> usize {
    fn lines(p: &Path) -> usize {
        let Ok(entries) = std::fs::read_dir(p) else { return 0 };
        entries
            .map(|e| e.unwrap().path())
            .map(|p| if p.is_dir() { lines(&p) } else { std::fs::read(p).unwrap().split(|b| *b == b'\n').count() - 1 })
            .sum()
    }
    lines(&dir.join("tmp/activity"))
}
fn refused(e: Envelope, reason: &str) {
    assert_eq!(e.outcome, Outcome::Failed, "{reason}: {e:?}");
    assert!(format!("{e:?}").contains(reason), "{reason}: {e:?}");
}

#[test]
fn ac1_ac5_a_person_records_and_the_stop_lists_every_segment() {
    let base = temp_dir("recording");
    let dir = new_project(&base);
    let track = Fake::new(SourceKind::ViewTrack, 150);
    let mut t = session(&base, PortKind::Cli, true, Recording::Allowed, std::slice::from_ref(&track));
    let before = journal_headers(&dir).len();
    refused(send(&mut t, STOP, obj(&[])), "NotRecording");
    send(&mut t, READ, obj(&[]));
    assert_eq!(activity(&dir), 0, "nothing is logged while nothing is recorded");

    let started = send(&mut t, START, sources(&["view_track"]));
    assert_eq!(started.outcome, Outcome::Committed, "{started:?}");
    let started = result(started);
    assert!(matches!(&started["retain_until"], V::Str(s) if s.ends_with('Z')));
    assert_eq!(track.told(), ["started"]);
    let logged = activity(&dir);
    send(&mut t, READ, obj(&[]));
    assert_eq!(activity(&dir), logged + 1);
    refused(send(&mut t, START, sources(&["view_track"])), "AlreadyRecording");
    let status = result(send(&mut t, STATUS, obj(&[])));
    assert_eq!((&status["active"], &status["recording_id"]), (&V::Bool(true), &started["recording_id"]));

    // A dry run of the stop tells nobody.
    let stop = fid_types::CommandId::parse(STOP).unwrap();
    let id = t.submit_dry_run(stop, obj(&[]), std::time::Duration::from_secs(60)).unwrap();
    t.pump(&mut ());
    let dry = t.take(id).unwrap().envelope;
    assert_eq!(dry.outcome, Outcome::DryRun, "{dry:?}");
    assert_eq!(track.told(), ["started"]);
    let stopped = send(&mut t, STOP, obj(&[]));
    assert_eq!(stopped.outcome, Outcome::Committed, "{stopped:?}");
    let stopped = result(stopped);
    let V::Arr(segments) = &stopped["segments"] else { panic!() };
    assert_eq!(segments.len(), 2, "150 keyframes are two segments");
    assert_eq!(track.told(), ["started", "stopping"]);
    let entries = commands(&dir);
    let expected = ["start_recording", "attach_track_segment", "attach_track_segment", "stop_recording"];
    assert_eq!(entries[entries.len() - 4..], expected.map(|c| format!("capture.{c}")));
    assert_eq!(journal_headers(&dir).len(), before + 4);

    // Nothing is active and nothing is logged any more, and what was recorded can be checked.
    assert_eq!(result(send(&mut t, STATUS, obj(&[])))["active"], V::Bool(false));
    let logged = activity(&dir);
    send(&mut t, READ, obj(&[]));
    assert_eq!(activity(&dir), logged);
    let checked = send(&mut t, "capture.verify_media@1", obj(&[("recording", started["recording_id"].clone())]));
    let V::Arr(rows) = &result(checked)["segments"] else { panic!() };
    assert_eq!(rows.iter().map(|r| text_at(r, &["segment"]).unwrap()).collect::<Vec<_>>(), ["ok", "ok"]);
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

/// Hands on what the pipeline finishes.
struct Send(SegmentSender);
impl Sink for Send {
    fn attach(&mut self, s: &Finished) -> Result<(), StopReason> {
        let (webm, manifest) = (s.webm.clone(), s.manifest.clone());
        let segment = Segment::Video { source: Source::Viewport.as_str(), seq: s.seq, webm, manifest };
        self.0.send(segment).then_some(()).ok_or(StopReason::NotAttached)
    }
}
/// A viewport that has shown 25 s at 30 frames a second when the recording stops.
#[derive(Default)]
struct Screen(Mutex<Option<SegmentSender>>);
impl SessionObserver for Screen {
    fn source(&self) -> SourceKind {
        SourceKind::ViewportVideo
    }
    fn started(&self, _: &RecordingSession, out: SegmentSender) {
        *self.0.lock().unwrap() = Some(out);
    }
    fn stopping(&self, recording: &str) {
        let send = self.0.lock().unwrap().take().unwrap();
        let params = EncodeParams { width: 2, height: 2, preset: Preset::Realtime, fps_hint: 30, threads: 1 };
        let writer = SegmentWriter::new(Times::default(), params, recording.into(), Source::Viewport);
        let mut pipeline = VideoPipeline::start(writer, Send(send)).unwrap();
        for i in 0..750 {
            let frame = |mono_ns| TimedFrame { rgba: vec![0; 16].into(), width: 2, height: 2, mono_ns };
            while let Err(e) = pipeline.push(frame(i * 1_000_000_000 / 30), FrameMeta::default()) {
                assert_eq!(e, PushError::Busy);
                std::thread::yield_now();
            }
        }
        assert_eq!(pipeline.stop().1, None);
    }
}

/// `VIZ.CAPTURE.VIDEO.PIPE` AC-1 and AC-2 through the journal and the store.
#[test]
fn a_25_second_video_is_attached_as_three_segments() {
    let base = temp_dir("recording-video");
    let dir = new_project(&base);
    let composition = Composition::workspace()
        .unwrap()
        .with_recording_sign(Arc::new(Sign::default()))
        .with_recording_observer(Arc::new(Screen::default()));
    let roots = roots("work", "export", &base);
    let mut h = InProcessHost::with_host(confirming_host(), PortKind::Cli, roots, composition).unwrap();
    h.confirm_human().unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let id = result(send(&mut t, START, sources(&["viewport_video"])))["recording_id"].clone();
    let V::Arr(segments) = result(send(&mut t, STOP, obj(&[])))["segments"].clone() else { panic!() };
    assert_eq!(segments.len(), 3);
    let report = result(send(&mut t, "capture.verify_media@1", obj(&[("recording", id)])));
    let row = |seq: f64| {
        let ok = ("segment", text("ok"));
        obj(&[("source", text("viewport")), ("seq", V::Num(seq)), ok, ("manifest", text("ok"))])
    };
    assert_eq!(report["segments"], V::Arr(vec![row(0.), row(1.), row(2.)]));
    drop(t);
    // The stored files are the frames: 300, 300 and 150 times of eight bytes, each time once.
    let store = fid_store::Store::open(&dir, OpenMode::Read).unwrap();
    let mut times = vec![];
    for (s, frames) in segments.iter().zip([300, 300, 150]) {
        let V::Str(s) = s else { panic!() };
        let digest = fid_types::Digest::parse(s).unwrap();
        let bytes = store.blobs().read_object(&digest, 1 << 20).unwrap();
        assert_eq!(bytes.len(), frames * 8);
        times.extend(bytes.chunks(8).map(|b| u64::from_le_bytes(b.try_into().unwrap())));
    }
    assert_eq!(times, (0..750).map(|i| i * 1_000_000_000 / 30).collect::<Vec<u64>>());
    drop(store);
    std::fs::remove_dir_all(base).unwrap();
}

/// A process that ended without a stop: whoever opens the project next records nothing by that, and
/// under a mandate a smaller recording does not count as the mandated one.
#[test]
fn an_interrupted_recording_is_reported_and_never_resumed() {
    let base = temp_dir("recording-interrupted");
    let dir = new_project(&base);
    let track = || [Fake::new(SourceKind::ViewTrack, 3), Fake::new(SourceKind::ViewportVideo, 0)];
    let mut t = session(&base, PortKind::Cli, true, Recording::Allowed, &track()[..1]);
    let id = result(send(&mut t, START, sources(&["view_track"])))["recording_id"].clone();
    drop(t);
    let before = activity(&dir);
    for (kind, person, rule) in [
        (PortKind::Cli, true, Recording::Forbidden),
        (PortKind::Mcp, false, Recording::Allowed),
        (PortKind::Cli, false, Recording::Allowed),
    ] {
        let observers = track();
        let mut t = session(&base, kind, person, rule, &observers);
        let status = result(send(&mut t, STATUS, obj(&[])));
        assert_eq!((&status["active"], &status["interrupted"]), (&V::Bool(false), &id));
        assert_eq!(status["unattached"], text("view_track: no segment"));
        send(&mut t, READ, obj(&[]));
        assert!(observers.iter().all(|o| o.told().is_empty()));
        assert_eq!(activity(&dir), before);
    }
    // Read-only, nothing is started or written either.
    let observers = track();
    let composition = Composition::workspace()
        .unwrap()
        .with_recording_sign(Arc::new(Sign::default()))
        .with_recording_observer(observers[0].clone());
    let roots = roots("work", "export", &base);
    let mut h = InProcessHost::with_host(plain_host(), PortKind::Cli, roots, composition).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Read).unwrap();
    let mut t = tracker(h.into_transport());
    send(&mut t, READ, obj(&[]));
    assert!(observers[0].told().is_empty() && activity(&dir) == before);
    drop(t);

    // Under a mandate a person's session records everything, whatever was left behind.
    let observers = track();
    let mut t = session(&base, PortKind::Cli, true, Recording::Mandated, &observers);
    let status = result(send(&mut t, STATUS, obj(&[])));
    assert_eq!(status["sources"], V::Arr(vec![text("view_track"), text("viewport_video")]));
    refused(send(&mut t, STOP, obj(&[])), "PolicyMandated");
    drop(t);
    // And without one a person closes what was interrupted.
    let mut t = session(&base, PortKind::Cli, true, Recording::Allowed, &[]);
    let closed = result(send(&mut t, STOP, obj(&[])));
    assert_eq!(closed["recording_id"], status["recording_id"]);
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

/// Sends segments of which every second one is not what its file says.
#[derive(Default)]
struct Liar(Mutex<Option<SegmentSender>>);
impl SessionObserver for Liar {
    fn source(&self) -> SourceKind {
        SourceKind::ViewTrack
    }
    fn started(&self, _: &RecordingSession, out: SegmentSender) {
        *self.0.lock().unwrap() = Some(out);
    }
    fn stopping(&self, recording: &str) {
        let out = self.0.lock().unwrap().take().unwrap();
        for (i, name) in ["another recording", recording, "a third", recording].into_iter().enumerate() {
            let viewport = format!("view {i}");
            let mut sampler = Sampler::new(name.into(), viewport.clone(), 0);
            sampler.sample(0, &fid_view::state::default_view_state(64, 48)).unwrap();
            let segment = sampler.finish().unwrap().unwrap();
            assert!(out.send(Segment::Track { viewport, segment }));
        }
    }
}
/// The stop is done, so a caller must not take it for undone and repeat it.
#[test]
fn a_segment_that_cannot_be_attached_is_named_in_the_result() {
    let base = temp_dir("recording-unattached");
    let dir = new_project(&base);
    let composition = Composition::workspace()
        .unwrap()
        .with_recording_sign(Arc::new(Sign::default()))
        .with_recording_observer(Arc::new(Liar::default()));
    let roots = roots("work", "export", &base);
    let mut h = InProcessHost::with_host(confirming_host(), PortKind::Cli, roots, composition).unwrap();
    h.confirm_human().unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    assert_eq!(send(&mut t, START, sources(&["view_track"])).outcome, Outcome::Committed);
    let stopped = send(&mut t, STOP, obj(&[]));
    assert_eq!(stopped.outcome, Outcome::Committed, "{stopped:?}");
    let stopped = result(stopped);
    assert!(matches!(&stopped["segments"], V::Arr(kept) if kept.len() == 2), "{stopped:?}");
    let V::Str(why) = &stopped["unattached"] else { panic!("{stopped:?}") };
    assert_eq!(why.matches("says something else").count(), 2, "{why}");
    // The journal says it for good: the stop entry lists both, and the check shows them as gaps.
    let V::Arr(missing) = &stopped["missing"] else { panic!("{stopped:?}") };
    let of: Vec<_> = missing.iter().map(|m| text_at(m, &["source"]).unwrap()).collect();
    assert_eq!(of, ["view_track:view 0", "view_track:view 2"]);
    let check = obj(&[("recording", stopped["recording_id"].clone())]);
    let V::Arr(gaps) = result(send(&mut t, "capture.verify_media@1", check))["gaps"].clone() else { panic!() };
    assert_eq!(gaps.iter().map(|g| text_at(g, &["source"]).unwrap()).collect::<Vec<_>>(), of);
    // Said once. A later recording is not blamed for it, and neither is an idle project.
    let status = result(send(&mut t, STATUS, obj(&[])));
    assert_eq!((&status["active"], status.get("unattached")), (&V::Bool(false), None));
    drop(t);
    assert_eq!(commands(&dir).iter().filter(|c| *c == "capture.attach_track_segment").count(), 2);
    std::fs::remove_dir_all(base).unwrap();
}

/// A recording on a full disk, in effect: nothing can be stored until there is room again.
#[test]
fn a_segment_that_cannot_be_stored_waits_and_is_attached_later() {
    let base = temp_dir("recording-full");
    let dir = new_project(&base);
    let track = Fake::new(SourceKind::ViewTrack, 3);
    let mut t = session(&base, PortKind::Cli, true, Recording::Allowed, std::slice::from_ref(&track));
    let id = result(send(&mut t, START, sources(&["view_track"])))["recording_id"].clone();
    // A file where the store makes its temporary files: every write fails, reads go on.
    let (tmp, aside) = (dir.join("blobs/tmp"), dir.join("blobs/aside"));
    std::fs::rename(&tmp, &aside).unwrap();
    std::fs::write(&tmp, b"").unwrap();
    let stopped = send(&mut t, STOP, obj(&[]));
    let said = format!("{stopped:?}");
    assert_eq!(stopped.outcome, Outcome::Failed, "{said}");
    assert!(
        said.contains("StopWaits") && said.contains("view_track:main segment 0 waits: it cannot be stored"),
        "{said}"
    );
    std::fs::remove_file(&tmp).unwrap();
    std::fs::rename(&aside, &tmp).unwrap();
    // There is room again: any call attaches it, and the stop then lists it.
    send(&mut t, READ, obj(&[]));
    let status = result(send(&mut t, STATUS, obj(&[])));
    assert_eq!((&status["segment_count"], status.get("unattached")), (&V::Num(1.), None), "{status:?}");
    assert_eq!((&status["active"], &status["stopping"]), (&V::Bool(false), &V::Bool(true)), "nothing is recorded now");
    refused(send(&mut t, START, sources(&["view_track"])), "waits to be stopped again");
    let stopped = result(send(&mut t, STOP, obj(&[])));
    assert!(matches!(&stopped["segments"], V::Arr(kept) if kept.len() == 1), "{stopped:?}");
    assert_eq!((&stopped["recording_id"], stopped.get("unattached")), (&id, None));
    assert_eq!(track.told(), ["started", "stopping"], "told once, though stopped twice");
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

/// Sends a segment that is too large to be read back, for a recording that it is not part of or is.
struct Huge(SourceKind, Mutex<Option<SegmentSender>>);
impl SessionObserver for Huge {
    fn source(&self) -> SourceKind {
        self.0
    }
    fn started(&self, _: &RecordingSession, out: SegmentSender) {
        *self.1.lock().unwrap() = Some(out);
    }
    fn stopping(&self, _: &str) {
        let bytes = vec![b' '; fid_capture::track::sample::MAX_SEGMENT_BYTES + 1];
        let digest = fid_types::Digest::from_bytes([0; 32]);
        let segment = fid_capture::track::sample::TrackSegment { seq: 0, bytes, digest };
        let out = self.1.lock().unwrap().take().unwrap();
        assert!(out.send(Segment::Track { viewport: "main".into(), segment }));
    }
}
#[test]
fn a_segment_that_can_never_be_attached_does_not_hold_up_the_stop() {
    let base = temp_dir("recording-huge");
    let dir = new_project(&base);
    let composition = Composition::workspace()
        .unwrap()
        .with_recording_sign(Arc::new(Sign::default()))
        .with_recording_observer(Arc::new(Huge(SourceKind::ViewTrack, Mutex::default())))
        .with_recording_observer(Arc::new(Huge(SourceKind::ViewportVideo, Mutex::default())));
    let roots = roots("work", "export", &base);
    let mut h = InProcessHost::with_host(confirming_host(), PortKind::Cli, roots, composition).unwrap();
    h.confirm_human().unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    for _ in 0..2 {
        send(&mut t, START, sources(&["view_track"]));
        let stopped = result(send(&mut t, STOP, obj(&[])));
        let (V::Str(why), V::Str(id)) = (&stopped["unattached"], &stopped["recording_id"]) else { panic!() };
        // One, of this recording: the viewport video was not asked for and is not asked to stop.
        assert_eq!((why.matches("too large").count(), why.contains(id)), (1, true), "{why}");
    }
    assert!(!commands(&dir).contains(&"capture.attach_track_segment".to_owned()));
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

/// The person is away while a source goes on: what waits is bounded, and what did not fit is said at the
/// next capture command and in the journal.
#[test]
fn an_idle_person_costs_segments_but_neither_memory_nor_silence() {
    let base = temp_dir("recording-idle");
    let dir = new_project(&base);
    let slow = Arc::new(Slow::default());
    let composition = Composition::workspace()
        .unwrap()
        .with_recording_sign(Arc::new(Sign::default()))
        .with_recording_observer(slow.clone());
    let roots = roots("work", "export", &base);
    let mut h = InProcessHost::with_host(confirming_host(), PortKind::Cli, roots, composition).unwrap();
    h.confirm_human().unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let id = result(send(&mut t, START, sources(&["view_track"])))["recording_id"].clone();
    let V::Str(recording) = &id else { panic!() };
    let out = slow.0.lock().unwrap().take().unwrap();
    // One waits already, from the start.
    let mut busy = track_segments(recording, "busy", FEED + 3);
    let last = busy.pop().unwrap();
    let kept: Vec<bool> = busy.into_iter().map(|s| out.send(s)).collect();
    assert_eq!(kept.iter().filter(|k| **k).count(), FEED - 1);
    // There is no room, but a viewport that has nothing in the queue still gets one segment in.
    assert!(out.send(track_segment(recording, "other")));
    assert!(!out.send(track_segments(recording, "other", 2).remove(1)));
    send(&mut t, READ, obj(&[]));
    assert!(out.send(last), "there is room again");
    // A capture command that fails for its own reason says it as well.
    let failed = send(&mut t, "capture.take_screenshot@1", obj(&[("width", V::Num(1.)), ("height", V::Num(1.))]));
    assert!(format!("{failed:?}").contains("is lost: the program did not store"), "{failed:?}");
    drop(out);
    let stopped = result(send(&mut t, STOP, obj(&[])));
    assert!(matches!(&stopped["missing"], V::Arr(m) if m.len() == 4), "{stopped:?}");
    assert_eq!(stopped["missing_total"], V::Num(4.));
    let checked = result(send(&mut t, "capture.verify_media@1", obj(&[("recording", id.clone())])));
    assert!(matches!(&checked["gaps"], V::Arr(g) if g.len() == 4), "{checked:?}");
    assert!(matches!(&checked["segments"], V::Arr(g) if g.len() == FEED + 2), "{checked:?}");
    drop(t);
    drop(dir);
    std::fs::remove_dir_all(base).unwrap();
}

/// Finishes one segment while it records, and a second one only long after the stop.
#[derive(Default)]
struct Slow(Mutex<Option<SegmentSender>>);
fn track_segment(recording: &str, viewport: &str) -> Segment {
    track_segments(recording, viewport, 1).remove(0)
}
fn track_segments(recording: &str, viewport: &str, count: usize) -> Vec<Segment> {
    let mut sampler = Sampler::new(recording.into(), viewport.into(), 0);
    let one = |i: usize| {
        sampler.sample(i as u64 * 1_000_000_000, &fid_view::state::default_view_state(64, 48)).unwrap();
        Segment::Track { viewport: viewport.into(), segment: sampler.finish().unwrap().unwrap() }
    };
    (0..count).map(one).collect()
}
impl SessionObserver for Slow {
    fn source(&self) -> SourceKind {
        SourceKind::ViewTrack
    }
    fn started(&self, session: &RecordingSession, out: SegmentSender) {
        assert!(out.send(track_segment(&session.id, "early")));
        *self.0.lock().unwrap() = Some(out);
    }
    fn stopping(&self, _: &str) {}
}
#[test]
fn a_source_that_does_not_finish_in_time_is_named_and_its_segment_comes_later() {
    let base = temp_dir("recording-slow");
    let dir = new_project(&base);
    let slow = Arc::new(Slow::default());
    let composition = Composition::workspace()
        .unwrap()
        .with_recording_sign(Arc::new(Sign::default()))
        .with_recording_observer(slow.clone());
    let roots = roots("work", "export", &base);
    let mut h = InProcessHost::with_host(confirming_host(), PortKind::Cli, roots, composition).unwrap();
    h.confirm_human().unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let id = result(send(&mut t, START, sources(&["view_track"])))["recording_id"].clone();
    // Any call attaches what is finished: a crash after it does not cost the segment.
    send(&mut t, READ, obj(&[]));
    assert_eq!(commands(&dir).last().unwrap(), "capture.attach_track_segment");
    let from = std::time::Instant::now();
    let stopped = result(send(&mut t, STOP, obj(&[])));
    assert!((4..20).contains(&from.elapsed().as_secs()), "waits its five seconds and no longer");
    assert!(matches!(&stopped["segments"], V::Arr(s) if s.len() == 1));
    assert!(matches!(&stopped["unattached"], V::Str(s) if s.contains("view_track has not finished")), "{stopped:?}");
    assert_eq!(stopped["unfinished"], V::Arr(vec![text("view_track")]));
    let V::Str(recording) = &id else { panic!() };
    let sender = slow.0.lock().unwrap().take().unwrap();
    assert!(sender.send(track_segment(recording, "late")));
    drop(sender);
    let status = result(send(&mut t, STATUS, obj(&[])));
    assert_eq!((&status["active"], status.get("unattached")), (&V::Bool(false), None), "{status:?}");
    let checked = result(send(&mut t, "capture.verify_media@1", obj(&[("recording", id)])));
    assert!(matches!(&checked["segments"], V::Arr(rows) if rows.len() == 2), "{checked:?}");
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

/// AC-2: an agent's or a script's call starts nothing and stops nothing, whatever the policy says.
#[test]
fn ac2_only_a_person_starts_a_recording() {
    let base = temp_dir("recording-agent");
    let dir = new_project(&base);
    for kind in [PortKind::Mcp, PortKind::Cli] {
        for rule in [Recording::Allowed, Recording::Mandated, Recording::Forbidden] {
            let both = [Fake::new(SourceKind::ViewTrack, 1), Fake::new(SourceKind::ViewportVideo, 0)];
            let sign = Arc::new(Sign::default());
            let mut t = signed(&base, kind, false, rule, &both, Some(sign.clone()));
            for (command, params) in [(START, sources(&["view_track"])), (STOP, obj(&[]))] {
                let e = send(&mut t, command, params);
                println!("{kind:?}: {e:?}");
                assert!(!matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{e:?}");
                // The bus files a request for a person, or refuses because the command is a person's.
                let is_kept = e.outcome == Outcome::RequestFiled || format!("{e:?}").contains("human_only");
                assert!(is_kept, "{e:?}");
            }
            assert!(both.iter().all(|o| o.told().is_empty()) && sign.shown.lock().unwrap().is_empty());
            assert_eq!(result(send(&mut t, STATUS, obj(&[])))["active"], V::Bool(false));
            assert_eq!(activity(&dir), 0);
        }
    }
    assert!(!commands(&dir).iter().any(|c| c.starts_with("capture.")));
    std::fs::remove_dir_all(base).unwrap();
}

/// A person's recording is named as such in its entry, in the status and on the sign.
#[test]
fn ac2_whoever_starts_a_recording_is_named() {
    let base = temp_dir("recording-by-person");
    new_project(&base);
    let (track, sign) = (Fake::new(SourceKind::ViewTrack, 150), Arc::new(Sign::default()));
    let mut t =
        signed(&base, PortKind::Cli, true, Recording::Allowed, std::slice::from_ref(&track), Some(sign.clone()));
    let started = result(send(&mut t, START, sources(&["view_track"])));
    assert_eq!((&started["started_by"], started.get("assistant")), (&text("person"), None));
    assert_eq!(sign.shown.lock().unwrap().last(), Some(&Some(StartedBy::Person)));
    let status = result(send(&mut t, STATUS, obj(&[])));
    assert_eq!((&status["active"], &status["started_by"]), (&V::Bool(true), &text("person")));
    assert_eq!(send(&mut t, STOP, obj(&[])).outcome, Outcome::Committed);
    assert_eq!(sign.shown.lock().unwrap().last(), Some(&None));
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

/// An assistant and a script cannot add anything to a recording themselves, not even what is stored and says that it
/// belongs to it.
#[test]
fn ac2_only_the_program_adds_to_a_recording() {
    let base = temp_dir("recording-added");
    let dir = new_project(&base);
    let mut t = filming(&base, Arc::default());
    let id = result(send(&mut t, START, sources(&["viewport_video"])))["recording_id"].clone();
    let V::Arr(segments) = result(send(&mut t, STOP, obj(&[])))["segments"].clone() else { panic!() };
    drop(t);
    let before = commands(&dir);
    // The refusal comes before the segment is looked at, so any manifest will do.
    let own = obj(&[
        ("recording_id", id.clone()),
        ("source", text("viewport")),
        ("seq", V::Num(0.)),
        ("segment", segments[0].clone()),
        ("manifest", segments[0].clone()),
    ]);
    for kind in [PortKind::Mcp, PortKind::Cli] {
        let mut t = session(&base, kind, false, Recording::Allowed, &[]);
        let e = send(&mut t, "capture.attach_segment@1", own.clone());
        assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
        match kind {
            PortKind::Mcp => refused(e, "only the program attaches a segment"),
            _ => {
                // Nor a view track. No surface has that command, so an assistant does not get this far.
                let track = obj(&[
                    ("recording_id", id.clone()),
                    ("viewport", text("main")),
                    ("seq", V::Num(0.)),
                    ("segment", segments[0].clone()),
                ]);
                refused(send(&mut t, "capture.attach_track_segment@1", track), "only the program attaches a segment");
            }
        }
    }
    assert_eq!(commands(&dir), before);
    std::fs::remove_dir_all(base).unwrap();
}

/// No picture is recorded that whoever sits at the computer cannot know of.
#[test]
fn ac8_no_sign_no_pictures() {
    let base = temp_dir("recording-sign");
    let dir = new_project(&base);
    let of = |kind| Fake::new(kind, 1);
    let all = [of(SourceKind::ViewTrack), of(SourceKind::ViewportVideo), of(SourceKind::WindowVideo)];
    let mut t = signed(&base, PortKind::Cli, true, Recording::Allowed, &all, None);
    for source in ["viewport_video", "window_video"] {
        refused(send(&mut t, START, sources(&["view_track", source])), "NoRecordingSign");
    }
    drop(t);
    let sign = Arc::new(Sign::default());
    sign.hide("a window is on another desktop");
    let mut t = signed(&base, PortKind::Cli, true, Recording::Allowed, &all, Some(sign.clone()));
    refused(send(&mut t, START, sources(&["window_video"])), "a window is on another desktop");
    assert!(all.iter().all(|o| o.told().is_empty()) && sign.shown.lock().unwrap().is_empty());
    drop(t);
    assert!(!commands(&dir).contains(&"capture.start_recording".to_owned()));
    std::fs::remove_dir_all(base).unwrap();
}

/// A host that records 25 s of video when it is told to stop.
fn filming(base: &Path, sign: Arc<Sign>) -> Track {
    let composition = Composition::workspace()
        .unwrap()
        .with_capture_policy(policy(Recording::Allowed))
        .with_recording_sign(sign)
        .with_recording_observer(Arc::new(Screen::default()));
    let roots = roots("work", "export", base);
    let mut h = InProcessHost::with_host(confirming_host(), PortKind::Cli, roots, composition).unwrap();
    h.confirm_human().unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

/// Pictures from a time in which the sign was hidden are thrown away, and the entry of the stop names them. It does
/// not matter that the sign is there again when somebody asks for them, nor that it goes away afterwards.
#[test]
fn ac8_what_is_recorded_out_of_sight_is_not_kept() {
    for is_back in [false, true] {
        let base = temp_dir("recording-out-of-sight");
        new_project(&base);
        let sign = Arc::new(Sign::default());
        let mut t = filming(&base, sign.clone());
        assert_eq!(send(&mut t, START, sources(&["viewport_video"])).outcome, Outcome::Committed);
        sign.hide("a window covers it");
        if is_back {
            sign.back();
        }
        let stopped = result(send(&mut t, STOP, obj(&[])));
        let V::Arr(missing) = &stopped["missing"] else { panic!("{stopped:?}") };
        let why = |m: &V| text_at(m, &["why"]).unwrap();
        assert!(why(&missing[0]).contains("the sign of the recording could not be seen all the time"), "{missing:?}");
        // The gap was in the time of the first segment or just after it. While the sign is hidden, all are.
        let V::Arr(kept) = &stopped["segments"] else { panic!() };
        assert_eq!((missing.len(), kept.len()), if is_back { (2, 1) } else { (3, 0) });
        drop(t);
        std::fs::remove_dir_all(base).unwrap();
    }
}

/// AC-9 with a real journal: a person's recording ends without a stop. An assistant, whose branch may have no entry of
/// it, is told of it but cannot close it. The person does, and then nobody hears of it any more.
#[test]
fn ac9_a_recording_is_seen_and_closed_from_another_branch() {
    let base = temp_dir("recording-branches");
    let dir = new_project(&base);
    // The assistant has its branch before there is a recording.
    drop(session(&base, PortKind::Mcp, false, Recording::Allowed, &[]));
    let track = Fake::new(SourceKind::ViewTrack, 150);
    let mut t = session(&base, PortKind::Cli, true, Recording::Allowed, std::slice::from_ref(&track));
    let id = result(send(&mut t, START, sources(&["view_track"])))["recording_id"].clone();
    drop(t);
    for (kind, person) in [(PortKind::Cli, true), (PortKind::Cli, false), (PortKind::Mcp, false)] {
        let mut t = session(&base, kind, person, Recording::Allowed, &[]);
        let status = result(send(&mut t, STATUS, obj(&[])));
        assert_eq!((&status["active"], &status["interrupted"]), (&V::Bool(false), &id));
        assert_eq!((&status["started_by"], status.get("assistant")), (&text("person"), None));
    }
    let e = send(&mut session(&base, PortKind::Mcp, false, Recording::Allowed, &[]), STOP, obj(&[]));
    assert!(!matches!(e.outcome, Outcome::Committed), "{e:?}");
    let mut t = session(&base, PortKind::Cli, true, Recording::Allowed, &[]);
    assert_eq!(result(send(&mut t, STOP, obj(&[])))["recording_id"], id);
    refused(send(&mut t, STOP, obj(&[])), "NotRecording");
    drop(t);
    for (kind, person) in [(PortKind::Mcp, false), (PortKind::Cli, true)] {
        let mut t = session(&base, kind, person, Recording::Allowed, &[]);
        assert_eq!(result(send(&mut t, STATUS, obj(&[]))).get("interrupted"), None, "{kind:?}");
    }
    assert_eq!(commands(&dir).iter().filter(|c| *c == "capture.stop_recording").count(), 1);

    let mut t = filming(&base, Arc::default());
    assert_eq!(send(&mut t, START, sources(&["viewport_video"])).outcome, Outcome::Committed);
    let V::Arr(segments) = result(send(&mut t, STOP, obj(&[])))["segments"].clone() else { panic!() };
    assert_eq!(segments.len(), 3);
    drop(t);
    let mut t = session(&base, PortKind::Cli, true, Recording::Allowed, &[]);
    let what = obj(&[("root", text("work")), ("items", segments[0].clone())]);
    let e = send(&mut t, "capture.export_media@1", what);
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

/// Only what the policy itself started has its name and cannot be stopped. Where it cannot record what it mandates,
/// nothing runs, a program neither, but the status says why.
#[test]
fn a_mandate_names_only_its_own_recording() {
    let base = temp_dir("recording-mandate-names");
    let dir = new_project(&base);
    let track = Fake::new(SourceKind::ViewTrack, 1);
    // This host has no viewport, so the policy starts nothing in it.
    let mut t = session(&base, PortKind::Cli, true, Recording::Mandated, std::slice::from_ref(&track));
    assert_eq!(result(send(&mut t, START, sources(&["view_track"])))["started_by"], text("person"));
    let e = send(&mut t, STOP, obj(&[]));
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    drop(t);
    let both = [Fake::new(SourceKind::ViewTrack, 1), Fake::new(SourceKind::ViewportVideo, 0)];
    let sign = Arc::new(Sign::default());
    sign.hide("a window is too small");
    let mut t = signed(&base, PortKind::Cli, true, Recording::Mandated, &both, Some(sign.clone()));
    let before = journal_headers(&dir).len();
    refused(send(&mut t, READ, obj(&[])), "a window is too small");
    refused(send(&mut t, "program.run@1", obj(&[])), "a window is too small");
    let status = result(send(&mut t, STATUS, obj(&[])));
    assert_eq!((&status["active"], &status["mandated"]), (&V::Bool(false), &V::Bool(true)));
    assert_eq!(status["not_recorded"], text("a window is too small"));
    assert_eq!(journal_headers(&dir).len(), before);
    // As soon as it can be seen, it records and works.
    sign.back();
    assert_eq!(send(&mut t, READ, obj(&[])).outcome, Outcome::Computed);
    assert_eq!(result(send(&mut t, STATUS, obj(&[])))["started_by"], text("policy"));
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn ac3_a_refused_start_journals_nothing() {
    let base = temp_dir("recording-policy");
    let dir = new_project(&base);
    let track = Fake::new(SourceKind::ViewTrack, 1);
    let mut t = session(&base, PortKind::Cli, true, Recording::Forbidden, std::slice::from_ref(&track));
    let before = journal_headers(&dir).len();
    let e = send(&mut t, START, sources(&["view_track"]));
    assert!(format!("{e:?}").contains("capture.recording"), "{e:?}");
    refused(e, "PolicyForbidden");
    drop(t);
    let mut t = session(&base, PortKind::Cli, true, Recording::Allowed, std::slice::from_ref(&track));
    refused(send(&mut t, START, sources(&["view_track", "window_video"])), "SourceUnavailable: window_video");
    refused(send(&mut t, START, sources(&["view_track", "view_track"])), "once each");
    assert_eq!(send(&mut t, START, sources(&[])).outcome, Outcome::Failed);
    assert!(track.told().is_empty());
    drop(t);
    assert!(journal_headers(&dir).len() <= before + 1, "at most the confirmation of the second session");
    assert!(!commands(&dir).contains(&"capture.start_recording".to_owned()));
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn ac4_a_mandate_records_without_being_asked_and_cannot_be_stopped() {
    let base = temp_dir("recording-mandate");
    let dir = new_project(&base);
    let fakes = [Fake::new(SourceKind::ViewTrack, 1), Fake::new(SourceKind::ViewportVideo, 0)];
    let mut t = session(&base, PortKind::Cli, true, Recording::Mandated, &fakes);
    let status = result(send(&mut t, STATUS, obj(&[])));
    assert_eq!((&status["active"], &status["mandated"]), (&V::Bool(true), &V::Bool(true)));
    assert_eq!(status["sources"], V::Arr(vec![text("view_track"), text("viewport_video")]));
    refused(send(&mut t, STOP, obj(&[])), "PolicyMandated");
    assert_eq!((fakes[0].told(), fakes[1].told()), (vec!["started".to_owned()], vec!["started".to_owned()]));
    drop(t);
    // The recording ended with its process. The next one starts its own.
    let fakes = [Fake::new(SourceKind::ViewTrack, 1), Fake::new(SourceKind::ViewportVideo, 0)];
    let mut t = session(&base, PortKind::Cli, true, Recording::Mandated, &fakes);
    let again = result(send(&mut t, STATUS, obj(&[])));
    assert_eq!(again["active"], V::Bool(true));
    assert_ne!(again["recording_id"], status["recording_id"]);
    assert_eq!(fakes[0].told(), ["started"]);
    drop(t);
    assert_eq!(commands(&dir).iter().filter(|c| *c == "capture.start_recording").count(), 2);
    // A host that shows no viewport has nothing to record, and works.
    let other = temp_dir("recording-headless");
    new_project(&other);
    let mut t = session(&other, PortKind::Cli, true, Recording::Mandated, &[]);
    assert_eq!(result(send(&mut t, STATUS, obj(&[])))["active"], V::Bool(false));
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
    std::fs::remove_dir_all(other).unwrap();
}
