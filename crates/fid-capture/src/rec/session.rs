//! `VIZ.CAPTURE.REC.SESSION`: what a recording is, and what a source of pictures or cameras must
//! offer to take part in one. The commands are in `fid-compose` (`capture/session.rs`).
use super::policy::MediaKind;
use crate::track::sample::TrackSegment;
use std::sync::mpsc::Receiver;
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

/// Takes part in recordings: one per host and source, for as long as the host lives.
pub trait SessionObserver: Send + Sync {
    fn source(&self) -> SourceKind;
    /// The start entry is committed. Must return at once.
    fn started(&self, session: &RecordingSession);
    /// Segments that are finished while the recording goes on. Must return at once. Asked with every
    /// call of the person in this host: a host whose person may be idle must ask for the status now and
    /// then, or a crash costs what was finished since.
    fn ready(&self) -> Vec<Segment> {
        vec![]
    }
    /// The recording is about to stop: sample nothing more and send the remaining segments. The
    /// sender is dropped when there are none left.
    fn stopping(&self, recording: &str) -> Receiver<Segment>;
}
