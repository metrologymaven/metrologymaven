//! Keyframes, patches and segments of a view track (spec node `VIZ.CAPTURE.TRACK.SAMPLE`).
//!
//! A [`Sampler`] is given one viewport's state as canonical JSON whenever the host's timer fires,
//! with the journal's monotonic time. Time is cut into intervals of [`INTERVAL_NS`] from the start
//! of the recording. An interval gets one keyframe at most; an interval that passed without a call
//! is noted as skipped and never made up for.
//!
//! A [`Segment`] holds the first state in full and for every keyframe the operations that lead to
//! it from the one before (RFC 6902 `add`, `remove` and `replace` with RFC 6901 paths). An array
//! that changed its length is replaced as a whole. The format is `fid-viewtrack@1`, canonical JSON:
//!
//! ```text
//! {"base": <state>, "format": "fid-viewtrack@1",
//!  "keyframes": [{"mono_ns": "<ns>", "ops": [{"op", "path", "value"?}, ..]}, ..],
//!  "recording_id", "seq", "skipped": [["<first interval>", "<last interval>"], ..], "viewport"}
//! ```
//!
//! Times and interval numbers are decimal text, because a JSON number is exact to 2^53 only.

use fid_canon::{parse, to_canonical_bytes, CValue};
use std::collections::BTreeMap;
use std::fmt;

/// `format` of a segment.
pub const FORMAT: &str = "fid-viewtrack@1";
/// One keyframe per viewport in each interval: 100 ms.
pub const INTERVAL_NS: u64 = 100_000_000;
/// Keyframes of a full segment.
pub const SEGMENT_KEYFRAMES: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackError {
    /// The document is no canonical `fid-viewtrack@1` segment.
    BadSegment,
    /// An operation does not apply to the state before it.
    BadPatch,
    /// A state with no canonical form.
    BadState,
}

impl TrackError {
    pub fn code(self) -> &'static str {
        match self {
            TrackError::BadSegment => "bad_segment",
            TrackError::BadPatch => "bad_patch",
            TrackError::BadState => "bad_state",
        }
    }
}

impl fmt::Display for TrackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for TrackError {}

// ------------------------------------------------------------------ patches

/// One change of a state. The path is a JSON Pointer; an empty one is the whole state.
#[derive(Debug, Clone, PartialEq)]
pub enum PatchOp {
    Add(String, CValue),
    Remove(String),
    Replace(String, CValue),
}

fn escaped(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// The operations that turn `from` into `to`, keys in order; none when they are equal.
pub fn diff(from: &CValue, to: &CValue) -> Vec<PatchOp> {
    fn walk(path: &str, a: &CValue, b: &CValue, out: &mut Vec<PatchOp>) {
        match (a, b) {
            (CValue::Obj(x), CValue::Obj(y)) => {
                for (k, v) in x {
                    let p = format!("{path}/{}", escaped(k));
                    match y.get(k) {
                        Some(w) => walk(&p, v, w, out),
                        None => out.push(PatchOp::Remove(p)),
                    }
                }
                let new = y.iter().filter(|(k, _)| !x.contains_key(*k));
                out.extend(new.map(|(k, v)| PatchOp::Add(format!("{path}/{}", escaped(k)), v.clone())));
            }
            (CValue::Arr(x), CValue::Arr(y)) if x.len() == y.len() => {
                for (i, (v, w)) in x.iter().zip(y).enumerate() {
                    walk(&format!("{path}/{i}"), v, w, out);
                }
            }
            _ if a == b => {}
            _ => out.push(PatchOp::Replace(path.to_owned(), b.clone())),
        }
    }
    let mut out = Vec::new();
    walk("", from, to, &mut out);
    out
}

impl PatchOp {
    fn path(&self) -> &str {
        match self {
            PatchOp::Add(p, _) | PatchOp::Remove(p) | PatchOp::Replace(p, _) => p,
        }
    }

    /// Applies the operation to `state`.
    fn apply(&self, state: &mut CValue) -> Result<(), TrackError> {
        const BAD: TrackError = TrackError::BadPatch;
        if self.path().is_empty() {
            let PatchOp::Replace(_, v) = self else { return Err(BAD) };
            *state = v.clone();
            return Ok(());
        }
        let keys = self.path().strip_prefix('/').ok_or(BAD)?.split('/');
        let mut keys: Vec<String> = keys.map(|k| k.replace("~1", "/").replace("~0", "~")).collect();
        let last = keys.pop().ok_or(BAD)?;
        let mut at = state;
        for k in &keys {
            at = match at {
                CValue::Obj(o) => o.get_mut(k),
                CValue::Arr(a) => k.parse::<usize>().ok().and_then(|i| a.get_mut(i)),
                _ => None,
            }
            .ok_or(BAD)?;
        }
        match (at, self) {
            (CValue::Obj(o), PatchOp::Add(_, v)) if !o.contains_key(&last) => {
                o.insert(last, v.clone());
            }
            (CValue::Obj(o), PatchOp::Remove(_)) => {
                o.remove(&last).ok_or(BAD)?;
            }
            (CValue::Obj(o), PatchOp::Replace(_, v)) => *o.get_mut(&last).ok_or(BAD)? = v.clone(),
            (CValue::Arr(a), PatchOp::Replace(_, v)) => {
                let slot = last.parse::<usize>().ok().and_then(|i| a.get_mut(i));
                *slot.ok_or(BAD)? = v.clone();
            }
            _ => return Err(BAD),
        }
        Ok(())
    }

    fn to_value(&self) -> CValue {
        let (op, value) = match self {
            PatchOp::Add(_, v) => ("add", Some(v)),
            PatchOp::Remove(_) => ("remove", None),
            PatchOp::Replace(_, v) => ("replace", Some(v)),
        };
        let mut o = BTreeMap::from([("op".to_owned(), text(op)), ("path".to_owned(), text(self.path()))]);
        if let Some(v) = value {
            o.insert("value".to_owned(), v.clone());
        }
        CValue::Obj(o)
    }

    fn from_value(v: &CValue) -> Option<PatchOp> {
        let CValue::Obj(o) = v else { return None };
        let (CValue::Str(op), CValue::Str(path)) = (o.get("op")?, o.get("path")?) else { return None };
        match (op.as_str(), o.get("value"), o.len()) {
            ("add", Some(v), 3) => Some(PatchOp::Add(path.clone(), v.clone())),
            ("replace", Some(v), 3) => Some(PatchOp::Replace(path.clone(), v.clone())),
            ("remove", None, 2) => Some(PatchOp::Remove(path.clone())),
            _ => None,
        }
    }
}

// ------------------------------------------------------------------ segments

/// One sampled state.
#[derive(Debug, Clone, PartialEq)]
pub struct Keyframe {
    /// The journal's monotonic time at which the state was read.
    pub mono_ns: u64,
    /// What changed since the keyframe before; empty for the first one of a segment.
    pub ops: Vec<PatchOp>,
}

/// Up to [`SEGMENT_KEYFRAMES`] keyframes of one viewport (module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub recording_id: String,
    pub viewport: String,
    /// From 0, per viewport.
    pub seq: u32,
    /// The state at the first keyframe.
    pub base: CValue,
    pub keyframes: Vec<Keyframe>,
    /// Runs of intervals without a keyframe, first and last, counted from the recording's start.
    pub skipped: Vec<(u64, u64)>,
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn number(v: &CValue) -> Option<u64> {
    match v {
        // One spelling only: no sign, no leading zero.
        CValue::Str(s) => s.parse::<u64>().ok().filter(|n| n.to_string() == *s),
        _ => None,
    }
}

impl Segment {
    /// The stored bytes, whose SHA-256 the journal entry carries.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, TrackError> {
        let frame = |k: &Keyframe| {
            let ops = CValue::Arr(k.ops.iter().map(PatchOp::to_value).collect());
            CValue::Obj([("mono_ns".to_owned(), text(&k.mono_ns.to_string())), ("ops".to_owned(), ops)].into())
        };
        let run = |(a, b): &(u64, u64)| CValue::Arr(vec![text(&a.to_string()), text(&b.to_string())]);
        let pairs = [
            ("base", self.base.clone()),
            ("format", text(FORMAT)),
            ("keyframes", CValue::Arr(self.keyframes.iter().map(frame).collect())),
            ("recording_id", text(&self.recording_id)),
            ("seq", CValue::Num(f64::from(self.seq))),
            ("skipped", CValue::Arr(self.skipped.iter().map(run).collect())),
            ("viewport", text(&self.viewport)),
        ];
        let doc = CValue::Obj(pairs.map(|(k, v)| (k.to_owned(), v)).into());
        to_canonical_bytes(&doc).map_err(|_| TrackError::BadState)
    }

    /// Reads stored bytes strictly: canonical, exactly the members of the format, 1 to
    /// [`SEGMENT_KEYFRAMES`] keyframes in time order, and patches that apply.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Segment, TrackError> {
        let read = || {
            let CValue::Obj(o) = parse(bytes).ok()? else { return None };
            if o.len() != 7 || o.get("format") != Some(&text(FORMAT)) {
                return None;
            }
            let string = |k: &str| match o.get(k) {
                Some(CValue::Str(s)) => Some(s.clone()),
                _ => None,
            };
            let list = |k: &str| match o.get(k) {
                Some(CValue::Arr(a)) => Some(a),
                _ => None,
            };
            let frame = |v: &CValue| {
                let CValue::Obj(f) = v else { return None };
                let CValue::Arr(ops) = f.get("ops").filter(|_| f.len() == 2)? else { return None };
                let ops = ops.iter().map(PatchOp::from_value).collect::<Option<_>>()?;
                Some(Keyframe { mono_ns: number(f.get("mono_ns")?)?, ops })
            };
            let run = |v: &CValue| match v {
                CValue::Arr(r) if r.len() == 2 => Some((number(r.first()?)?, number(r.last()?)?)),
                _ => None,
            };
            let seq = match o.get("seq") {
                Some(CValue::Num(n)) if n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n) => *n as u32,
                _ => return None,
            };
            Some(Segment {
                recording_id: string("recording_id")?,
                viewport: string("viewport")?,
                seq,
                base: o.get("base")?.clone(),
                keyframes: list("keyframes")?.iter().map(frame).collect::<Option<_>>()?,
                skipped: list("skipped")?.iter().map(run).collect::<Option<_>>()?,
            })
        };
        let s: Segment = read().ok_or(TrackError::BadSegment)?;
        let times: Vec<u64> = s.keyframes.iter().map(|k| k.mono_ns).collect();
        let ordered = times.windows(2).all(|w| w.first() < w.last());
        let count = (1..=SEGMENT_KEYFRAMES).contains(&times.len());
        let first_is_base = s.keyframes.first().is_some_and(|k| k.ops.is_empty());
        if !ordered || !count || !first_is_base || s.to_canonical_bytes()? != bytes {
            return Err(TrackError::BadSegment);
        }
        s.states()?;
        Ok(s)
    }

    /// The state at every keyframe.
    pub fn states(&self) -> Result<Vec<CValue>, TrackError> {
        let mut now = self.base.clone();
        let mut out = Vec::with_capacity(self.keyframes.len());
        for k in &self.keyframes {
            k.ops.iter().try_for_each(|op| op.apply(&mut now))?;
            out.push(now.clone());
        }
        Ok(out)
    }
}

// ------------------------------------------------------------------ sampling

/// Samples one viewport of one recording (module docs).
#[derive(Debug, Clone)]
pub struct Sampler {
    recording_id: String,
    viewport: String,
    start_ns: u64,
    seq: u32,
    /// The interval of the last keyframe.
    last: Option<u64>,
    state: Option<CValue>,
    open: Option<Segment>,
}

impl Sampler {
    /// A sampler for a recording that started at `start_ns` of the journal's monotonic clock.
    pub fn new(recording_id: &str, viewport: &str, start_ns: u64) -> Sampler {
        let (recording_id, viewport) = (recording_id.to_owned(), viewport.to_owned());
        Sampler { recording_id, viewport, start_ns, seq: 0, last: None, state: None, open: None }
    }

    /// Takes the state read at `mono_ns`. The interval's first state is its keyframe; a second one,
    /// or a time before the last, is ignored. Returns a segment when this keyframe fills it.
    pub fn sample(&mut self, mono_ns: u64, state: &CValue) -> Option<Segment> {
        let interval = mono_ns.checked_sub(self.start_ns)?.checked_div(INTERVAL_NS)?;
        let due = self.last.map_or(0, |l| l.saturating_add(1));
        if interval < due {
            return None;
        }
        let ops = match (&self.open, &self.state) {
            (Some(_), Some(before)) => diff(before, state),
            _ => Vec::new(),
        };
        let segment = self.open.get_or_insert_with(|| Segment {
            recording_id: self.recording_id.clone(),
            viewport: self.viewport.clone(),
            seq: self.seq,
            base: state.clone(),
            keyframes: Vec::new(),
            skipped: Vec::new(),
        });
        if interval > due {
            segment.skipped.push((due, interval.saturating_sub(1)));
        }
        segment.keyframes.push(Keyframe { mono_ns, ops });
        let full = segment.keyframes.len() >= SEGMENT_KEYFRAMES;
        (self.last, self.state) = (Some(interval), Some(state.clone()));
        if full {
            self.stop()
        } else {
            None
        }
    }

    /// Ends the open segment: what is left when the recording stops.
    pub fn stop(&mut self) -> Option<Segment> {
        let segment = self.open.take()?;
        self.seq = self.seq.saturating_add(1);
        Some(segment)
    }
}
