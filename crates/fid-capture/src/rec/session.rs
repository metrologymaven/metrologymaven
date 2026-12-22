//! `VIZ.CAPTURE.REC.SESSION`: what a recording is, and what a source of pictures or cameras must
//! offer to take part in one. The commands are in `fid-compose` (`capture/session.rs`).
use super::policy::MediaKind;
use crate::track::sample::TrackSegment;
use std::{
    collections::BTreeMap,
    sync::{
        mpsc::{channel, Receiver, RecvTimeoutError, SendError, Sender},
        Arc, Mutex, PoisonError,
    },
    time::Duration,
};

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
/// The lost segments of a host. The first ones are named, and all are counted.
#[derive(Debug, Default)]
pub struct Losses {
    pub named: Vec<Lost>,
    /// How many each recording lost, the named ones included.
    pub total: BTreeMap<String, u64>,
}
impl Losses {
    pub fn total_of(&self, recording: &str) -> u64 {
        self.total.get(recording).copied().unwrap_or(0)
    }
}
pub type LostList = Arc<Mutex<Losses>>;
/// Most lost segments that are named. A recording that loses more has long been useless.
pub const MAX_LOST: usize = 1000;

/// Notes a loss. This is the only way for a segment to go, so none goes silently.
pub fn note_lost(list: &LostList, recording: &str, segment: &Segment, why: &str) {
    let mut list = locked(list);
    let total = list.total.entry(recording.to_owned()).or_default();
    *total = total.saturating_add(1);
    if list.named.len() < MAX_LOST {
        let (source, seq) = (segment.source(), segment.seq());
        list.named.push(Lost { recording: recording.to_owned(), source, seq, why: why.to_owned() });
    }
}

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Finished segments of one source that may wait for the host. While its person does nothing the host
/// takes none, so this is also what an idle recording holds in memory: 80 seconds of video. When this
/// many wait, each viewport that has none among them may still add one: at a stop every viewport
/// finishes its last segment at the same moment.
pub const FEED: usize = 8;

/// How many segments of each viewport wait.
type Waiting = Arc<Mutex<BTreeMap<String, usize>>>;

/// Where an observer puts finished segments. When the last clone is dropped the source is done.
#[derive(Debug, Clone)]
pub struct SegmentSender {
    recording: String,
    to: Sender<Segment>,
    waiting: Waiting,
    lost: LostList,
}
/// Where the host takes them.
#[derive(Debug)]
pub struct SegmentReceiver {
    from: Receiver<Segment>,
    waiting: Waiting,
}
impl SegmentReceiver {
    pub fn recv_timeout(&self, wait: Duration) -> Result<Segment, RecvTimeoutError> {
        let segment = self.from.recv_timeout(wait)?;
        let (mut waiting, source) = (locked(&self.waiting), segment.source());
        if let Some(n) = waiting.get_mut(&source) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                waiting.remove(&source);
            }
        }
        Ok(segment)
    }
}
impl SegmentSender {
    pub fn new(recording: &str, lost: &LostList) -> (Self, SegmentReceiver) {
        // The channel itself has no limit; `send` keeps to that of FEED.
        let (to, from) = channel();
        let waiting = Waiting::default();
        let receiver = SegmentReceiver { from, waiting: Arc::clone(&waiting) };
        (Self { recording: recording.to_owned(), to, waiting, lost: Arc::clone(lost) }, receiver)
    }
    /// Never waits for the host. `false`: the segment is lost, because the host has not taken the ones
    /// before it. That is noted, and the host says it with its next answer.
    pub fn send(&self, segment: Segment) -> bool {
        let source = segment.source();
        let mut waiting = locked(&self.waiting);
        let refused = if waiting.values().sum::<usize>() >= FEED && waiting.contains_key(&source) {
            segment
        } else {
            match self.to.send(segment) {
                Ok(()) => {
                    *waiting.entry(source).or_default() += 1;
                    return true;
                }
                Err(SendError(segment)) => segment,
            }
        };
        drop(waiting);
        note_lost(&self.lost, &self.recording, &refused, "the program did not store the segments before it in time");
        false
    }
}

/// Takes part in recordings: one per host and source, for as long as the host lives.
pub trait SessionObserver: Send + Sync {
    fn source(&self) -> SourceKind;
    /// The start entry is committed. Must return at once. Every segment goes to `out` as soon as it is
    /// finished. The host takes them with every call of its person, so a host whose person may be idle
    /// asks for the status now and then: segments beyond [`FEED`] are lost.
    fn started(&self, session: &RecordingSession, out: SegmentSender);
    /// The recording is about to stop: sample nothing more, send what remains and drop the sender. May
    /// return before that is done.
    fn stopping(&self, recording: &str);
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn segment(viewport: usize, seq: u32) -> Segment {
        let segment = TrackSegment { seq, bytes: vec![], digest: fid_types::Digest::from_bytes([0; 32]) };
        Segment::Track { viewport: viewport.to_string(), segment }
    }

    #[test]
    fn at_a_stop_every_viewport_gets_its_last_segment_in() {
        let lost = LostList::default();
        let (out, from) = SegmentSender::new("r", &lost);
        assert!((0..3 * FEED).all(|v| out.send(segment(v, 0))));
        assert!(!out.send(segment(1, 1)), "a second one waits for room");
        for v in 0..3 * FEED {
            assert_eq!(from.recv_timeout(Duration::ZERO).unwrap(), segment(v, 0));
        }
        assert!((0..FEED as u32).all(|n| out.send(segment(1, 2 + n))));
        assert!(!out.send(segment(1, 99)));
        drop(from);
        assert!(!out.send(segment(2, 1)), "nobody takes it any more");
        assert_eq!(locked(&lost).total_of("r"), 3);
    }

    #[test]
    fn losses_beyond_the_named_ones_are_counted() {
        let lost = LostList::default();
        for n in 0..MAX_LOST as u32 + 7 {
            note_lost(&lost, if n % 2 == 0 { "a" } else { "b" }, &segment(0, n), "why");
        }
        let lost = locked(&lost);
        assert_eq!(lost.named.len(), MAX_LOST);
        assert_eq!((lost.total_of("a"), lost.total_of("b"), lost.total_of("c")), (504, 503, 0));
    }
}
