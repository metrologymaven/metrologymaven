//! `VIZ.CAPTURE.TRACK.SAMPLE`: ten times a second the state of one viewport, as a full state at the
//! start of each segment and changes after it. The caller gives the time and the state it read at
//! that time, and stores and attaches what a call returns; nothing here waits or opens a file.
use super::patch::{apply, diff, Op};
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue as V};
use fid_types::Digest;
use fid_view_state::state::ViewState;
use std::collections::BTreeMap;

pub const FORMAT: &str = "fid-viewtrack@1";
pub const INTERVAL_NS: u64 = 100_000_000;
/// Ten seconds of keyframes.
pub const SEGMENT_KEYFRAMES: usize = 100;
/// Largest segment that is read back.
pub const MAX_SEGMENT_BYTES: usize = 64 << 20;
const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackError {
    /// The view state has no canonical form (a number that is not finite).
    InvalidView,
    /// The time is before that of the last keyframe.
    TimeRegressed,
    /// Not a segment of this format.
    Malformed,
}

/// A finished segment in canonical JSON, ready to store and attach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackSegment {
    pub seq: u32,
    pub bytes: Vec<u8>,
    pub digest: Digest,
}

struct Open {
    base: V,
    keyframes: Vec<V>,
    skipped: Vec<V>,
}

/// The track of one viewport in one recording.
pub struct Sampler {
    recording: String,
    viewport: String,
    start_ns: u64,
    /// First interval that has no keyframe yet.
    next: u64,
    last_ns: u64,
    seq: u32,
    shown: Option<V>,
    /// Passed since the last keyframe; they belong to the segment of the next one.
    missed: Vec<V>,
    open: Option<Open>,
}

fn ns(v: u64) -> V {
    V::Str(v.to_string())
}
fn obj<const N: usize>(fields: [(&str, V); N]) -> V {
    V::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

impl Sampler {
    pub fn new(recording: String, viewport: String, start_ns: u64) -> Self {
        Self {
            recording,
            viewport,
            start_ns,
            next: 0,
            last_ns: start_ns,
            seq: 0,
            shown: None,
            missed: vec![],
            open: None,
        }
    }

    /// When the next keyframe is due.
    pub fn due_ns(&self) -> u64 {
        self.start_ns.saturating_add(self.next.saturating_mul(INTERVAL_NS))
    }

    /// Records `view`, read at `now_ns`. Before the next interval begins this does nothing, so no
    /// interval gets two keyframes; intervals that went by without one are noted as skipped.
    /// Returns the segment that this keyframe filled.
    pub fn sample(&mut self, now_ns: u64, view: &ViewState) -> Result<Option<TrackSegment>, TrackError> {
        if now_ns < self.last_ns {
            return Err(TrackError::TimeRegressed);
        }
        let interval = (now_ns - self.start_ns) / INTERVAL_NS;
        if interval < self.next {
            return Ok(None);
        }
        let bytes = view.to_canonical_bytes().map_err(|_| TrackError::InvalidView)?;
        let state = parse_with_limits(&bytes, bytes.len(), MAX_DEPTH).map_err(|_| TrackError::InvalidView)?;
        if interval > self.next {
            // One entry for all intervals in a row, however long the sampler stood still.
            self.missed.push(V::Arr(vec![ns(self.due_ns()), ns(self.start_ns + interval * INTERVAL_NS)]));
        }
        let open = self.open.get_or_insert_with(|| Open { base: state.clone(), keyframes: vec![], skipped: vec![] });
        let ops = match &self.shown {
            Some(before) if !open.keyframes.is_empty() => diff(before, &state),
            _ => vec![],
        };
        open.skipped.append(&mut self.missed);
        open.keyframes.push(obj([("mono_ns", ns(now_ns)), ("ops", V::Arr(ops.iter().map(Op::to_value).collect()))]));
        let full = open.keyframes.len() >= SEGMENT_KEYFRAMES;
        self.shown = Some(state);
        self.next = interval + 1;
        self.last_ns = now_ns;
        if full {
            self.finish()
        } else {
            Ok(None)
        }
    }

    /// Closes the open segment, if it has a keyframe.
    pub fn finish(&mut self) -> Result<Option<TrackSegment>, TrackError> {
        let Some(open) = self.open.take() else { return Ok(None) };
        let segment = obj([
            ("format", V::Str(FORMAT.into())),
            ("recording_id", V::Str(self.recording.clone())),
            ("viewport", V::Str(self.viewport.clone())),
            ("seq", V::Num(self.seq.into())),
            ("base", open.base),
            ("keyframes", V::Arr(open.keyframes)),
            ("skipped", V::Arr(open.skipped)),
        ]);
        let bytes = to_canonical_bytes(&segment).map_err(|_| TrackError::InvalidView)?;
        let seq = self.seq;
        self.seq += 1;
        Ok(Some(TrackSegment { seq, digest: Digest::from_bytes(digest_bytes(&bytes).0), bytes }))
    }
}

/// A segment read back: the state at every keyframe.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub recording: String,
    pub viewport: String,
    pub seq: u32,
    /// Time and canonical view state, in time order.
    pub states: Vec<(u64, Vec<u8>)>,
}

/// Recording, viewport and sequence number of a segment that is well formed throughout.
pub type Head = (String, String, u32);

/// Checks a whole segment and says what it belongs to. Holds one state at a time.
pub fn check(bytes: &[u8]) -> Result<Head, TrackError> {
    parse(bytes, |_, _| Some(())).ok_or(TrackError::Malformed)
}

/// Reads a segment and rebuilds the state at each of its keyframes. The states of a large view
/// are much larger than the file: for a segment from elsewhere use [`check`] or [`visit`].
pub fn read(bytes: &[u8]) -> Result<Track, TrackError> {
    let mut states = vec![];
    let head = visit(bytes, |time, state| {
        states.push((time, to_canonical_bytes(state).ok()?));
        Some(())
    })?;
    let (recording, viewport, seq) = head;
    Ok(Track { recording, viewport, seq, states })
}

/// Shows every keyframe with its state, in time order, until `see` returns `None`.
pub fn visit(bytes: &[u8], see: impl FnMut(u64, &V) -> Option<()>) -> Result<Head, TrackError> {
    parse(bytes, see).ok_or(TrackError::Malformed)
}
fn parse(bytes: &[u8], mut see: impl FnMut(u64, &V) -> Option<()>) -> Option<Head> {
    let V::Obj(o) = parse_with_limits(bytes, MAX_SEGMENT_BYTES, MAX_DEPTH + 8).ok()? else { return None };
    let text = |o: &BTreeMap<String, V>, k: &str| if let Some(V::Str(s)) = o.get(k) { Some(s.clone()) } else { None };
    if text(&o, "format")? != FORMAT {
        return None;
    }
    let seq = match o.get("seq")? {
        V::Num(n) if *n >= 0. && *n <= f64::from(u32::MAX) && n.fract() == 0. => *n as u32,
        _ => return None,
    };
    let V::Arr(keyframes) = o.get("keyframes")? else { return None };
    if keyframes.is_empty() || keyframes.len() > SEGMENT_KEYFRAMES {
        return None;
    }
    let mut state = o.get("base")?.clone();
    let mut last = None;
    for k in keyframes {
        let V::Obj(k) = k else { return None };
        let time: u64 = text(k, "mono_ns")?.parse().ok()?;
        if last.is_some_and(|before: u64| before >= time) {
            return None;
        }
        let V::Arr(ops) = k.get("ops")? else { return None };
        state = apply(&state, &ops.iter().map(Op::from_value).collect::<Option<Vec<_>>>()?)?;
        last = Some(time);
        see(time, &state)?;
    }
    Some((text(&o, "recording_id")?, text(&o, "viewport")?, seq))
}
