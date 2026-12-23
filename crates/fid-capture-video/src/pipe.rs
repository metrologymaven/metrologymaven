//! Cuts timestamped frames into segments of about ten seconds (`VIZ.CAPTURE.VIDEO.PIPE`). Storing
//! a finished segment and attaching it to the journal is the caller's [`Sink`]: this crate opens
//! nothing. [`SegmentWriter`] does the work in the caller's thread, [`VideoPipeline`] in its own.
use crate::encode::{EncodeError, EncodeParams, EncodedSegment, SegmentEncoder, TimedFrame};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue as V};
use fid_types::Digest;
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{channel, Receiver, Sender},
        Arc, OnceLock,
    },
    thread::JoinHandle,
};

/// A segment ends at the first frame at least this long after its first one.
pub const SEGMENT_NS: u64 = 10_000_000_000;
pub const FORMAT: &str = "capture-segment@1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Viewport,
    Window,
    /// Frames of a scripted animation. Their times are its playback times.
    Animation,
}
impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewport => "viewport",
            Self::Window => "window",
            Self::Animation => "animation",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameMeta {
    /// Monotonic times between which the source dropped frames before this one.
    pub dropped_before: Option<(u64, u64)>,
    /// Panels blanked out in this frame.
    pub redactions: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushError {
    /// Not later than the frame before. The recording goes on.
    NonMonotonicFrame,
    /// The queue is full. The caller drops the frame and reports the gap with the next one.
    Busy,
    Encode(EncodeError),
    Manifest,
    /// The pipeline ended early, for this reason. No further frame is taken.
    Stopped(StopReason),
}
/// Why a pipeline ended before it was asked to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    StorageFull,
    /// The journal did not take the entry of a segment.
    NotAttached,
    Encode(EncodeError),
    Manifest,
    /// The worker thread could not be started or did not end in order.
    Worker,
}
impl From<EncodeError> for PushError {
    fn from(e: EncodeError) -> Self {
        Self::Encode(e)
    }
}

/// A finished segment and its manifest, ready to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub seq: u32,
    pub webm: Vec<u8>,
    pub manifest: Vec<u8>,
    pub segment_digest: Digest,
    pub manifest_digest: Digest,
}

/// The digests one `capture.attach_segment@1` entry carries.
pub fn sha256(bytes: &[u8]) -> Digest {
    Digest::from_bytes(digest_bytes(bytes).0)
}

#[derive(Default)]
struct Rows {
    times: Vec<u64>,
    drops: Vec<(u64, u64)>,
    redactions: u64,
}

/// One recording of one source.
pub struct SegmentWriter<E> {
    encoder: E,
    params: EncodeParams,
    recording: String,
    source: Source,
    seq: u32,
    last: Option<u64>,
    open: Option<Rows>,
    /// Closed by a frame that then could not be encoded; the next `finish` hands it over.
    closed: Option<Finished>,
}

impl<E: SegmentEncoder> SegmentWriter<E> {
    pub fn new(encoder: E, params: EncodeParams, recording: String, source: Source) -> Self {
        Self { encoder, params, recording, source, seq: 0, last: None, open: None, closed: None }
    }

    /// Returns the segment that this frame closed, if it closed one.
    pub fn push(&mut self, frame: &TimedFrame, meta: FrameMeta) -> Result<Option<Finished>, PushError> {
        if self.last.is_some_and(|t| t >= frame.mono_ns) {
            return Err(PushError::NonMonotonicFrame);
        }
        let full =
            self.open.as_ref().and_then(|r| r.times.first()).is_some_and(|&first| frame.mono_ns - first >= SEGMENT_NS);
        let done = if full { self.finish()? } else { None };
        let encoded = match &self.open {
            Some(_) => self.encoder.push(frame),
            None => self.encoder.begin(self.params).and_then(|()| self.encoder.push(frame)),
        };
        if let Err(e) = encoded {
            self.closed = done;
            return Err(e.into());
        }
        if self.open.is_none() {
            self.open = Some(Rows::default());
        }
        if let Some(rows) = &mut self.open {
            rows.times.push(frame.mono_ns);
            rows.drops.extend(meta.dropped_before);
            rows.redactions += u64::from(meta.redactions);
        }
        self.last = Some(frame.mono_ns);
        Ok(done)
    }

    /// Closes the open segment, if there is one. After a push that failed, this is the segment
    /// before that frame.
    pub fn finish(&mut self) -> Result<Option<Finished>, PushError> {
        if let Some(closed) = self.closed.take() {
            return Ok(Some(closed));
        }
        let Some(rows) = self.open.take() else { return Ok(None) };
        let segment = self.encoder.finish()?;
        let manifest = self.manifest(&rows, &segment).ok_or(PushError::Manifest)?;
        let seq = self.seq;
        self.seq += 1;
        Ok(Some(Finished {
            seq,
            segment_digest: sha256(&segment.webm),
            manifest_digest: sha256(&manifest),
            webm: segment.webm,
            manifest,
        }))
    }

    fn manifest(&self, rows: &Rows, segment: &EncodedSegment) -> Option<Vec<u8>> {
        // Nanoseconds do not fit a JSON number exactly, so they are decimal strings.
        let ns = |v: u64| V::Str(v.to_string());
        let n = |v: u64| V::Num(v as f64);
        let text = |s: &str| V::Str(s.to_owned());
        to_canonical_bytes(&V::Obj(BTreeMap::from([
            ("format".into(), text(FORMAT)),
            ("recording_id".into(), text(&self.recording)),
            ("seq".into(), n(self.seq.into())),
            ("source".into(), text(self.source.as_str())),
            ("width".into(), n(self.params.width.into())),
            ("height".into(), n(self.params.height.into())),
            ("frame_count".into(), n(rows.times.len() as u64)),
            ("first_mono_ns".into(), ns(segment.first_mono_ns)),
            ("last_mono_ns".into(), ns(segment.last_mono_ns)),
            ("frame_mono_ns".into(), V::Arr(rows.times.iter().map(|&t| ns(t)).collect())),
            ("dropped".into(), V::Arr(rows.drops.iter().map(|&(a, b)| V::Arr(vec![ns(a), ns(b)])).collect())),
            ("redactions".into(), n(rows.redactions)),
            ("encoder".into(), text(&segment.encoder_id)),
            ("segment_sha256".into(), text(sha256(&segment.webm).as_str())),
        ])))
        .ok()
    }
}

/// Frames that may wait for the encoder, the one it works on included.
pub const QUEUE: usize = 8;

/// Where finished segments go: stored first, then attached by `capture.attach_segment@1`.
pub trait Sink: Send {
    fn attach(&mut self, segment: &Finished) -> Result<(), StopReason>;
}

/// Encodes in a thread of its own, so that a source that must not wait can feed it.
pub struct VideoPipeline {
    frames: Option<Sender<(TimedFrame, FrameMeta)>>,
    waiting: Arc<AtomicUsize>,
    stopped: Arc<OnceLock<StopReason>>,
    worker: Option<JoinHandle<Vec<Digest>>>,
    last: Option<u64>,
}

impl VideoPipeline {
    pub fn start<E, S>(writer: SegmentWriter<E>, sink: S) -> Result<Self, StopReason>
    where
        E: SegmentEncoder + Send + 'static,
        S: Sink + 'static,
    {
        let (frames, queue) = channel();
        let waiting = Arc::new(AtomicUsize::new(0));
        let stopped = Arc::new(OnceLock::new());
        let (count, reason) = (Arc::clone(&waiting), Arc::clone(&stopped));
        let worker = std::thread::Builder::new()
            .name("capture-video".into())
            .spawn(move || work(writer, sink, &queue, &count, &reason))
            .map_err(|_| StopReason::Worker)?;
        Ok(Self { frames: Some(frames), waiting, stopped, worker: Some(worker), last: None })
    }

    /// Takes a frame or says at once why not. Never waits for the encoder.
    pub fn push(&mut self, frame: TimedFrame, meta: FrameMeta) -> Result<(), PushError> {
        if let Some(reason) = self.stopped.get() {
            return Err(PushError::Stopped(reason.clone()));
        }
        if self.last.is_some_and(|t| t >= frame.mono_ns) {
            return Err(PushError::NonMonotonicFrame);
        }
        // Only this thread adds, so the count can only fall between the test and the addition.
        if self.waiting.load(Ordering::Acquire) >= QUEUE {
            return Err(PushError::Busy);
        }
        let time = frame.mono_ns;
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let sent = self.frames.as_ref().is_some_and(|f| f.send((frame, meta)).is_ok());
        if !sent {
            return Err(PushError::Stopped(self.stopped.get().cloned().unwrap_or(StopReason::Worker)));
        }
        self.last = Some(time);
        Ok(())
    }

    /// Encodes what waits, attaches the open segment, and returns the digests of all segments
    /// attached and the reason if the pipeline had ended early.
    pub fn stop(mut self) -> (Vec<Digest>, Option<StopReason>) {
        drop(self.frames.take());
        match self.worker.take().map(JoinHandle::join) {
            Some(Ok(done)) => (done, self.stopped.get().cloned()),
            _ => (vec![], Some(StopReason::Worker)),
        }
    }
}

fn work<E: SegmentEncoder, S: Sink>(
    mut writer: SegmentWriter<E>,
    mut sink: S,
    queue: &Receiver<(TimedFrame, FrameMeta)>,
    waiting: &AtomicUsize,
    stopped: &OnceLock<StopReason>,
) -> Vec<Digest> {
    let mut done = vec![];
    let mut keep = |segment: Option<Finished>| -> Result<(), StopReason> {
        if let Some(s) = segment {
            sink.attach(&s)?;
            done.push(s.segment_digest);
        }
        Ok(())
    };
    let why = |e| match e {
        PushError::Encode(e) => StopReason::Encode(e),
        PushError::Stopped(r) => r,
        PushError::Manifest | PushError::NonMonotonicFrame | PushError::Busy => StopReason::Manifest,
    };
    let mut result = Ok(());
    for (frame, meta) in queue {
        result = writer.push(&frame, meta).map_err(why).and_then(&mut keep);
        waiting.fetch_sub(1, Ordering::AcqRel);
        if result.is_err() {
            break;
        }
    }
    // What was encoded before a failure is still attached, unless attaching is what failed.
    let rest = match result {
        Err(StopReason::StorageFull | StopReason::NotAttached) => Ok(()),
        _ => writer.finish().map_err(why).and_then(&mut keep),
    };
    if let Err(reason) = result.and(rest) {
        let _ = stopped.set(reason);
    }
    done
}
