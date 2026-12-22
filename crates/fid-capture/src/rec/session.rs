//! `VIZ.CAPTURE.REC.SESSION`: what a recording is, and what a source of pictures or cameras must
//! offer to take part in one. The commands are in `fid-compose` (`capture/session.rs`).
use super::policy::MediaKind;
use crate::track::sample::TrackSegment;
use std::sync::{
    mpsc::{sync_channel, Receiver, SyncSender, TrySendError},
    Arc, Mutex, PoisonError,
};
use std::time::Duration;

/// How long a stop waits for all observers together.
pub const FLUSH: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SourceKind {
    ViewTrack,
    ViewportVideo,
    WindowVideo,
}
impl SourceKind {
    pub const ALL: [Self; 3] = [Self::ViewTrack, Self::ViewportVideo, Self::WindowVideo];
    /// What a mandated recording has.
    pub const MANDATED: [Self; 2] = [Self::ViewTrack, Self::ViewportVideo];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ViewTrack => "view_track",
            Self::ViewportVideo => "viewport_video",
            Self::WindowVideo => "window_video",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
    /// What the recording policy is asked about.
    pub fn medium(self) -> MediaKind {
        match self {
            Self::ViewTrack => MediaKind::ViewTrack,
            Self::ViewportVideo => MediaKind::ViewportVideo,
            Self::WindowVideo => MediaKind::WindowVideo,
        }
    }
}

/// A recording as its start entry describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingSession {
    pub id: String,
    pub sources: Vec<SourceKind>,
    /// `None`: every viewport.
    pub viewport: Option<String>,
    pub started_mono_ns: u64,
    pub retain_until: Option<String>,
}

/// A finished piece of media. Whoever commands the session stores and attaches it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    /// The WebM file and its `capture-segment@1` manifest, which names recording and number.
    Video {
        source: &'static str,
        seq: u32,
        webm: Vec<u8>,
        manifest: Vec<u8>,
    },
    Track {
        viewport: String,
        segment: TrackSegment,
    },
}

impl Segment {
    /// What it was recorded from, as `verify_media` names it.
    pub fn source(&self) -> String {
        match self {
            Self::Video { source, .. } => (*source).to_owned(),
            Self::Track { viewport, .. } => format!("{}:{viewport}", SourceKind::ViewTrack.as_str()),
        }
    }
    pub fn seq(&self) -> u32 {
        match self {
            Self::Video { seq, .. } => *seq,
            Self::Track { segment, .. } => segment.seq,
        }
    }
    pub fn bytes(&self) -> usize {
        match self {
            Self::Video { webm, manifest, .. } => webm.len() + manifest.len(),
            Self::Track { segment, .. } => segment.bytes.len(),
        }
    }
}

/// A segment that was recorded and will never be in the journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lost {
    pub recording: String,
    pub source: String,
    pub seq: u32,
    pub why: String,
}
pub type LostList = Arc<Mutex<Vec<Lost>>>;
/// Most lost segments that are named. A recording that loses more has long been useless.
const MAX_LOST: usize = 1000;

/// Notes a loss. This is the only way for a segment to go, so none goes silently.
pub fn note_lost(list: &LostList, recording: &str, segment: &Segment, why: &str) {
    let mut list = list.lock().unwrap_or_else(PoisonError::into_inner);
    if list.len() < MAX_LOST {
        let (source, seq) = (segment.source(), segment.seq());
        list.push(Lost { recording: recording.to_owned(), source, seq, why: why.to_owned() });
    }
}

/// Finished segments of one source that may wait for the host. While its person does nothing the host
/// takes none, so this is also what an idle recording holds in memory: 80 seconds of video.
pub const FEED: usize = 8;

/// Where an observer puts finished segments. When the last clone is dropped the source is done.
#[derive(Debug, Clone)]
pub struct SegmentSender {
    recording: String,
    to: SyncSender<Segment>,
    lost: LostList,
}
impl SegmentSender {
    pub fn new(recording: &str, lost: &LostList) -> (Self, Receiver<Segment>) {
        let (to, from) = sync_channel(FEED);
        (Self { recording: recording.to_owned(), to, lost: Arc::clone(lost) }, from)
    }
    /// Never waits. `false`: the segment is lost, because the host has not taken the ones before it.
    /// That is noted, and the host says it with its next answer.
    pub fn send(&self, segment: Segment) -> bool {
        match self.to.try_send(segment) {
            Ok(()) => true,
            Err(TrySendError::Full(s) | TrySendError::Disconnected(s)) => {
                note_lost(&self.lost, &self.recording, &s, "the program did not store the segments before it in time");
                false
            }
        }
    }
}

/// Takes part in recordings: one per host and source, for as long as the host lives.
pub trait SessionObserver: Send + Sync {
    fn source(&self) -> SourceKind;
    /// The start entry is committed. Must return at once. Every segment goes to `out` as soon as it is
    /// finished. The host takes them with every call of its person, so a host whose person may be idle
    /// asks for the status now and then: more than [`FEED`] waiting segments are lost.
    fn started(&self, session: &RecordingSession, out: SegmentSender);
    /// The recording is about to stop: sample nothing more, send what remains and drop the sender. May
    /// return before that is done.
    fn stopping(&self, recording: &str);
}
