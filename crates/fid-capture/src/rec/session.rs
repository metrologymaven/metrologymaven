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
    /// Whether it records what a window shows, which only happens while the sign can be seen.
    pub fn is_picture(self) -> bool {
        matches!(self, Self::ViewportVideo | Self::WindowVideo)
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

/// Who started a recording, which everybody can see. Today that is a person or the policy: nothing starts one for a
/// script or an assistant, but an entry that says so is named rightly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartedBy {
    Person,
    Script,
    /// With the name that the host connects it under.
    Assistant(Option<String>),
    /// The policy of the machine, which mandates it.
    Policy,
}
impl StartedBy {
    /// Longest name of an assistant that is kept, and longest one that a sign shows, in characters.
    pub const NAME: usize = 64;
    pub const SHOWN: usize = 24;

    /// Takes out of a name what could change how the words around it are read.
    pub fn assistant(name: Option<&str>) -> Self {
        let plain = |c: &char| {
            !c.is_control()
                && !"\"\u{200e}\u{200f}".contains(*c)
                && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        };
        let name: String = name.unwrap_or_default().chars().filter(plain).take(Self::NAME).collect();
        Self::Assistant(Some(name.trim().to_owned()).filter(|n| !n.is_empty()))
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Script => "script",
            Self::Assistant(_) => "assistant",
            Self::Policy => "policy",
        }
    }
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Assistant(name) => name.as_deref(),
            _ => None,
        }
    }
    /// The name as a sign has it, with a mark where it is cut.
    fn shown(name: &str) -> String {
        if name.chars().count() <= Self::SHOWN {
            return name.to_owned();
        }
        name.chars().take(Self::SHOWN - 3).chain("...".chars()).collect()
    }
    pub fn parse(kind: &str, name: Option<&str>) -> Option<Self> {
        Some(match kind {
            "person" => Self::Person,
            "script" => Self::Script,
            "assistant" => Self::assistant(name),
            "policy" => Self::Policy,
            _ => return None,
        })
    }
    /// For a narrow window.
    pub fn short(&self) -> String {
        match self {
            Self::Assistant(Some(name)) => format!("by \"{}\"", Self::shown(name)),
            Self::Assistant(None) => "by an assistant".to_owned(),
            Self::Person | Self::Script | Self::Policy => format!("by a {}", self.kind()),
        }
    }
    /// For the sign and for whoever hears it read out.
    pub fn words(&self) -> String {
        match self {
            Self::Person => "started by a person".to_owned(),
            Self::Script => "started by a script".to_owned(),
            Self::Assistant(Some(name)) => format!("started by the assistant \"{}\"", Self::shown(name)),
            Self::Assistant(None) => "started by an assistant".to_owned(),
            Self::Policy => "started by the policy of this computer".to_owned(),
        }
    }
}

/// How the sign of a recording is seen at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    /// Why not every open window shows the sign, or could show it before a recording starts. `None`: all do.
    pub hidden: Option<String>,
    /// How often the sign was hidden in any window since the program began. It never goes back, so that a gap is
    /// found although the sign is there again.
    pub lapses: u64,
}

/// The sign in the windows of a host that a recording runs. Without it a host records no pictures.
pub trait RecordingSign: Send + Sync {
    /// Both values of one and the same moment, so from under one lock.
    fn seen(&self) -> Seen;
    /// A recording has started, or none runs any more. Must return at once.
    fn show(&self, session: Option<&RecordingSession>);
}

/// Whether the sign of one recording was seen, from its start to its stop.
#[derive(Clone, Default)]
pub struct Sight(Option<Arc<Watch>>);
struct Watch {
    sign: Arc<dyn RecordingSign>,
    start: Seen,
    /// How it was when the recording was stopped. After that the sign is gone, and rightly.
    end: Mutex<Option<Seen>>,
}
impl std::fmt::Debug for Sight {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Sight").field(&self.now()).finish()
    }
}
impl Sight {
    pub fn of(sign: Option<&Arc<dyn RecordingSign>>) -> Self {
        let watch = |sign: &Arc<dyn RecordingSign>| {
            Arc::new(Watch { start: sign.seen(), sign: Arc::clone(sign), end: Mutex::default() })
        };
        Self(sign.map(watch))
    }
    /// The sources are told to stop: what they still send was recorded before.
    pub fn end(&self) {
        let now = self.now();
        if let Some(watch) = &self.0 {
            locked(&watch.end).get_or_insert(now);
        }
    }
    fn now(&self) -> Seen {
        let Some(watch) = &self.0 else {
            return Seen { hidden: Some("this program cannot show that it records".to_owned()), lapses: 0 };
        };
        let end = locked(&watch.end).clone();
        end.unwrap_or_else(|| watch.sign.seen())
    }
    fn start(&self) -> Seen {
        self.0.as_ref().map_or_else(|| self.now(), |w| w.start.clone())
    }
}
/// How the sign was seen when a source sent its last segment, and whether there was a gap in the time of that.
#[derive(Debug)]
struct Mark {
    seen: Seen,
    had_gap: bool,
}

/// A recording as its start entry describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingSession {
    pub id: String,
    pub started_by: StartedBy,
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

/// Finished segments of one source that may wait for the host. While nobody calls the host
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
    sight: Sight,
    marks: Arc<Mutex<BTreeMap<String, Mark>>>,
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
    pub fn new(recording: &str, lost: &LostList, sight: &Sight) -> (Self, SegmentReceiver) {
        // The channel itself has no limit; `send` keeps to that of FEED.
        let (to, from) = channel();
        let waiting = Waiting::default();
        let receiver = SegmentReceiver { from, waiting: Arc::clone(&waiting) };
        let (recording, lost) = (recording.to_owned(), Arc::clone(lost));
        (Self { recording, to, waiting, lost, sight: sight.clone(), marks: Arc::default() }, receiver)
    }
    /// Never waits for the host. `false`: the segment is lost, because the host has not taken the ones before it.
    /// That is noted, and the host says it with its next answer. So is the loss of pictures from a time when the
    /// sign was hidden, which are thrown away here; the source goes on, because the sign may come back. A source
    /// sends its segments in order and without a gap between them, so that each covers the time since the one
    /// before.
    pub fn send(&self, segment: Segment) -> bool {
        let source = segment.source();
        if matches!(segment, Segment::Video { .. }) {
            let now = self.sight.now();
            let mut marks = locked(&self.marks);
            let last = marks.remove(&source).unwrap_or_else(|| Mark { seen: self.sight.start(), had_gap: false });
            let had_gap = now.hidden.is_some() || last.seen.hidden.is_some() || now.lapses != last.seen.lapses;
            marks.insert(source.clone(), Mark { seen: now.clone(), had_gap });
            drop(marks);
            // A segment is sent a little after its last picture, so a gap in between belongs to the next one.
            if had_gap || last.had_gap {
                let why = now.hidden.map_or(String::new(), |why| format!(": {why}"));
                let why = format!("the sign of the recording could not be seen all the time{why}");
                note_lost(&self.lost, &self.recording, &segment, &why);
                // The source goes on: the sign may come back.
                return true;
            }
        }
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

/// Takes part in recordings, with at most one stream of video of each source: one per host and source, for as long as the host lives.
pub trait SessionObserver: Send + Sync {
    fn source(&self) -> SourceKind;
    /// The start entry is committed. Must return at once. Every segment goes to `out` as soon as it is
    /// finished. The host takes them with every call, so a host whose caller may be idle
    /// asks for the status now and then: segments beyond [`FEED`] are lost. So are pictures from a time in which
    /// the [`RecordingSign`] was hidden.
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
        let (out, from) = SegmentSender::new("r", &lost, &Sight::default());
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
    fn a_name_cannot_change_the_words_around_it() {
        let by = StartedBy::assistant(Some(" Bot\" and no\n\u{202e}body "));
        assert_eq!(by.words(), "started by the assistant \"Bot and nobody\"");
        // Cut in the sign with a mark, and long enough in the entry to tell two apart.
        let long = StartedBy::assistant(Some(&"x".repeat(99)));
        assert_eq!(long.name().unwrap().len(), StartedBy::NAME);
        assert_eq!(long.short(), format!("by \"{}...\"", "x".repeat(21)));
        assert_eq!(StartedBy::assistant(Some(" \t")).words(), "started by an assistant");
        for by in [StartedBy::Person, StartedBy::Script, StartedBy::Policy, by, StartedBy::Assistant(None)] {
            assert_eq!(StartedBy::parse(by.kind(), by.name()), Some(by));
        }
    }

    /// The sign is asked for the time in which a segment was recorded, and not for the time when somebody takes it.
    #[test]
    fn a_segment_from_a_time_without_the_sign_is_lost() {
        #[derive(Default)]
        struct Sign(Mutex<Seen>);
        impl RecordingSign for Sign {
            fn seen(&self) -> Seen {
                locked(&self.0).clone()
            }
            fn show(&self, _: Option<&RecordingSession>) {}
        }
        impl Sign {
            fn hide(&self) {
                let mut now = locked(&self.0);
                *now = Seen { hidden: Some("covered".into()), lapses: now.lapses + 1 };
            }
            fn back(&self) {
                locked(&self.0).hidden = None;
            }
        }
        let video = |seq| Segment::Video { source: "viewport", seq, webm: vec![], manifest: vec![] };
        let sign = Arc::new(Sign::default());
        sign.hide();
        sign.back();
        let dynamic: Arc<dyn RecordingSign> = sign.clone();
        // What is kept of six segments, when `at` happens before each of them is sent.
        let kept = |at: &dyn Fn(u32, &Sign, &Sight)| {
            let (lost, sight) = (LostList::default(), Sight::of(Some(&dynamic)));
            let (out, from) = SegmentSender::new("r", &lost, &sight);
            for seq in 0..6 {
                at(seq, &sign, &sight);
                assert!(out.send(video(seq)), "the source goes on");
            }
            // Hidden when somebody takes them.
            sign.hide();
            let kept: Vec<u32> =
                std::iter::from_fn(|| from.recv_timeout(Duration::ZERO).ok()).map(|s| s.seq()).collect();
            sign.back();
            let named: Vec<u32> = locked(&lost).named.iter().map(|l| l.seq).collect();
            assert_eq!(kept.len() + named.len(), 6, "every one that is not kept is named");
            assert!(locked(&lost).named.iter().all(|l| l.why.contains("could not be seen all the time")));
            kept
        };
        assert_eq!(kept(&|_, _, _| {}), [0, 1, 2, 3, 4, 5], "gaps before the recording do not count");
        // Away and back while segment 2 is recorded, or a moment later, before it is sent: also not the next one.
        let blink = |seq, sign: &Sign, _: &Sight| {
            if seq == 2 {
                sign.hide();
                sign.back()
            }
        };
        assert_eq!(kept(&blink), [0, 1, 4, 5]);
        // Away from segment 1 to 3. The first one after it was hidden at its beginning.
        let long = |seq, sign: &Sign, _: &Sight| match seq {
            1 => sign.hide(),
            4 => sign.back(),
            _ => {}
        };
        assert_eq!(kept(&long), [0]);
        // The last ones come after the stop, when the sign is gone.
        let ended = |seq, sign: &Sign, sight: &Sight| {
            if seq == 3 {
                sight.end();
                sign.hide()
            }
        };
        assert_eq!(kept(&ended), [0, 1, 2, 3, 4, 5]);
        sign.back();
        // Hidden when it starts, after the start was allowed.
        sign.hide();
        assert_eq!(
            kept(&|seq, sign: &Sign, _: &Sight| if seq == 0 {
                sign.back()
            }),
            [2, 3, 4, 5]
        );
        // A view track is no picture.
        sign.hide();
        let (lost, sight) = (LostList::default(), Sight::of(Some(&dynamic)));
        let (out, from) = SegmentSender::new("r", &lost, &sight);
        assert!(out.send(segment(1, 0)) && from.recv_timeout(Duration::ZERO).is_ok());
        // Without a sign there are no pictures at all.
        let (out, from) = SegmentSender::new("other", &lost, &Sight::default());
        assert!(out.send(video(0)));
        assert_eq!((locked(&lost).total_of("other"), from.recv_timeout(Duration::ZERO).is_ok()), (1, false));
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
