//! Cuts timestamped frames into segments of about ten seconds (`VIZ.CAPTURE.VIDEO.PIPE`). Storing
//! a finished segment and attaching it to the journal is the caller's: this crate opens nothing.
use crate::encode::{EncodeError, EncodeParams, EncodedSegment, SegmentEncoder, TimedFrame};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue as V};
use fid_types::Digest;
use std::collections::BTreeMap;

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
    Encode(EncodeError),
    Manifest,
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
}

impl<E: SegmentEncoder> SegmentWriter<E> {
    pub fn new(encoder: E, params: EncodeParams, recording: String, source: Source) -> Self {
        Self { encoder, params, recording, source, seq: 0, last: None, open: None }
    }

    /// Returns the segment that this frame closed, if it closed one.
    pub fn push(&mut self, frame: &TimedFrame, meta: FrameMeta) -> Result<Option<Finished>, PushError> {
        if self.last.is_some_and(|t| t >= frame.mono_ns) {
            return Err(PushError::NonMonotonicFrame);
        }
        let full =
            self.open.as_ref().and_then(|r| r.times.first()).is_some_and(|&first| frame.mono_ns - first >= SEGMENT_NS);
        let done = if full { self.finish()? } else { None };
        if self.open.is_none() {
            self.encoder.begin(self.params)?;
            self.open = Some(Rows::default());
        }
        self.encoder.push(frame)?;
        if let Some(rows) = &mut self.open {
            rows.times.push(frame.mono_ns);
            rows.drops.extend(meta.dropped_before);
            rows.redactions += u64::from(meta.redactions);
        }
        self.last = Some(frame.mono_ns);
        Ok(done)
    }

    /// Closes the open segment, if there is one.
    pub fn finish(&mut self) -> Result<Option<Finished>, PushError> {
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
