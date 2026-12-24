//! The kernel call behind a value of a project (spec node `TRUST.REPLAY.VALUE`, D-127).
//!
//! A package names the values it is about in [`VALUES_PATH`], and says there only where they are. What the kernel was
//! asked is read from the events in the journal, asked again, and compared with the value:
//!
//! 1. The entry is in the segment, and its events fulfil the commitment in its header.
//! 2. One event [`FEATURE_FITTED`] in it makes the element in the stage, with the digest of the row.
//! 3. The value names a point set. An earlier event [`POINT_SET_CREATED`] made it, and its value has the digest that
//!    the fit names.
//! 4. The points become `points@1` and the parameters `fit-params@1` (`fid-kernel`). This crate does not link the
//!    kernel, so it has its own writers; tests hold them against the originals.
//! 5. The output of the kernel has the digest and the numbers of the value.
//!
//! Then the value is what the kernel calculates from these points. The name of the element is what somebody called it;
//! nothing here checks it.
//!
//! # A later value
//!
//! [`Judged::later`] is the last entry that sets the slot of the element to another digest: by itself, by making the
//! element (again), or by opening the stage of a run with it. The events are looked at in the order of the stream, up to
//! [`Judgement::until`]. A later value could be in an entry whose events are not there or were changed, so a value
//! before one of those is at best [`Reason::LaterUnread`]; [`Judgement::unread`] counts them. Undo and branches are not
//! followed.
//!
//! # What cannot be calculated again
//!
//! [`Reason`]. A member that is not known is never passed over: it could say how the value came to be.

use crate::select::{
    as_obj, attested_kernel, bad, canonical, checked_line, get, get_digest, get_str, is_algorithm_id, lines,
    parse_json, parse_salt, sha256, Obj, SelectError, SEGMENT_PATH,
};
use fid_canon::CValue;
use fid_types::Digest;
use std::collections::BTreeMap;

/// The member of a package that names its values.
pub const VALUES_PATH: &str = "results/values.json";
/// Most rows in it.
pub const MAX_VALUES: usize = 100_000;
/// Most bytes of it.
pub const MAX_VALUES_BYTES: u64 = 64 * 1024 * 1024;
/// Most points of a point set in an event (`GEO.TYPES.GIVEN`).
pub const MAX_POINTS: usize = 10_000;

/// The events that are read.
pub const FEATURE_FITTED: &str = "FeatureFitted";
pub const POINT_SET_CREATED: &str = "PointSetCreated";
const ELEMENT_SLOT_SET: &str = "ElementSlotSet";
const RUN_STAGE_OPENED: &str = "RunStageOpened";

/// Largest output of the kernel that is read. That of a fit through 10,000 points has some 200 kB.
const MAX_OUTPUT_BYTES: usize = 2 * 1024 * 1024;

/// First bytes of `points@1`, with the flags for no normals.
const POINTS_HEAD: [u8; 8] = *b"FIDPTS\x01\x00";

/// Members of a value that come from more than one call, or from settings that the kernel does not take in one.
const MORE_THAN_A_CALL: [&str; 10] = [
    "axis_bound",
    "chain",
    "curve",
    "outline",
    "place",
    "rejection",
    "segment_of",
    "spline",
    "tangent",
    "trust_region",
];
/// Those of [`MORE_THAN_A_CALL`] that the kernel takes in one call by now (`fit-settings@1`), which this module does not
/// translate: the settings of the inscribed and the tangential fits.
const NOT_YET: [&str; 3] = ["params.tangent", "params.trust_region", "tangent"];
/// The limit of a paraboloid's focal length (`params.dish.focal_cond_limit`) that the kernel's own call has.
const FOCAL_COND_LIMIT: f64 = 0.05;
/// Members that the application adds and the output of the kernel does not have.
const NOT_OF_THE_KERNEL: [&str; 7] =
    ["frame", "local_optimum_only", "off_plane", "optimum", "rules", "search", "zone_width"];
/// Members that are compared or that the call is made from.
const READ: [&str; 11] = [
    "algorithm",
    "certificate",
    "diagnostics",
    "feature",
    "input",
    "output_digest",
    "params",
    "params_digest",
    "residuals",
    "seed",
    "stats",
];

/// Where a value of the project is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Row {
    pub element: String,
    pub stage: String,
    /// The hash of the entry that made it.
    pub entry: Digest,
    /// The digest of the value.
    pub digest: Digest,
}

/// One call of the kernel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub algorithm: String,
    /// `fit-params@1`.
    pub params: Vec<u8>,
    pub seed: Option<u64>,
    /// `points@1`.
    pub input: Vec<u8>,
    /// The kernel that the entry names; [`crate::select::NO_KERNEL_MANIFEST`] for none.
    pub kernel: Digest,
}

/// A kernel that answers calls.
pub trait Kernel {
    /// The bytes of the output, or why there is none.
    fn output(&mut self, call: &Call) -> Result<Vec<u8>, Reason>;

    /// Whether the time for all of it is over. It is asked before each value.
    fn over(&self) -> bool {
        false
    }
}

/// Why a value cannot be calculated again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// The segment does not have the entry.
    EntryMissing,
    /// The events of the entry are not in the package, or are not those of its commitment.
    EventsUnread,
    /// The points are not in an event of an earlier entry that can be read.
    PointsMissing,
    /// A setting or a step that the kernel does not take in one call: the member that says so.
    MoreThanACall(String),
    /// A member that is not known here.
    NewerForm(String),
    /// The entry names no kernel.
    KernelUnnamed,
    /// The kernel that the entry names is not there: what was looked for.
    KernelUnavailable(String),
    /// What the kernel said instead of an output.
    Kernel(String),
    /// The time was over before this value.
    Late,
    /// The kernel calculates the value, but the project may have another one since: the events of a later entry are not
    /// in the package, or (`changed`) are not those of its commitment.
    LaterUnread { entry: Digest, changed: bool },
}

impl Reason {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            Reason::EntryMissing => "ENTRY_MISSING",
            Reason::EventsUnread => "EVENTS_UNREAD",
            Reason::PointsMissing => "POINTS_MISSING",
            Reason::MoreThanACall(_) => "MORE_THAN_A_CALL",
            Reason::NewerForm(_) => "NEWER_FORM",
            Reason::KernelUnnamed => "KERNEL_UNNAMED",
            Reason::KernelUnavailable(_) => "KERNEL_UNAVAILABLE",
            Reason::Kernel(_) => "KERNEL",
            Reason::Late => "BUDGET",
            Reason::LaterUnread { changed: false, .. } => "LATER_STEPS_UNREAD",
            Reason::LaterUnread { changed: true, .. } => "LATER_STEPS_CHANGED",
        }
    }

    /// The reason for a person.
    pub fn sentence(&self) -> String {
        match self {
            Reason::EntryMissing => "The step that made this value is not in the package.".into(),
            Reason::EventsUnread => "The record of the step that made this value is missing or was changed.".into(),
            Reason::PointsMissing => "The points of this value are not in the package.".into(),
            Reason::MoreThanACall(what) if NOT_YET.contains(&what.as_str()) => {
                "This version of the program cannot calculate this kind of fit again.".into()
            }
            Reason::MoreThanACall(_) => {
                "This value comes from several calculations or settings that the kernel does not offer as one call."
                    .into()
            }
            Reason::NewerForm(_) => "This value was written by a newer version than this program knows.".into(),
            Reason::KernelUnnamed => {
                "The project does not say which version of the calculation program made this value.".into()
            }
            Reason::KernelUnavailable(why) => {
                format!("The version of the calculation program that made this value is not here: {why}.")
            }
            Reason::Kernel(why) => format!("The kernel gave no result: {why}."),
            Reason::Late => "The time for the replay was over before this value.".into(),
            Reason::LaterUnread { entry, changed } => {
                let what = if *changed { "was changed after the project wrote it" } else { "is not in the package" };
                format!("The record of the later step {entry} {what}, and that step may have given it another value.")
            }
        }
    }
}

/// What is said of one value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The kernel calculates this value from these points. `unchecked` are the members that its output does not have.
    Same {
        unchecked: Vec<String>,
    },
    /// The kernel calculates another value: the first member that differs.
    Other {
        what: String,
    },
    /// The package contradicts itself, so the kernel was not asked: what does not fit.
    Contradiction {
        what: String,
    },
    Cannot(Reason),
}

/// One row with what is said of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    pub row: Row,
    /// What the project calls the element. Somebody typed it, and nothing here checks it.
    pub name: Option<String>,
    pub answer: Answer,
    /// The last entry that gives the element another value in the stage.
    pub later: Option<Digest>,
}

/// All rows, and how far was looked for later values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judgement {
    pub values: Vec<Judged>,
    /// The last entry of the segment.
    pub until: Option<Digest>,
    /// Commands of the segment whose events could not be read.
    pub unread: usize,
}

/// Why there is no call: the value contradicts something, or it cannot be calculated again.
enum Stop {
    Other(String),
    Contradiction(String),
    Cannot(Reason),
}

fn contradiction(what: &str) -> Stop {
    Stop::Contradiction(what.to_string())
}

fn newer(what: &str) -> Stop {
    Stop::Cannot(Reason::NewerForm(what.to_string()))
}

// ------------------------------------------------------------------ rows

/// The rows of [`VALUES_PATH`].
///
/// # Errors
/// They are not in the form of the spec node.
pub fn parse_rows(bytes: &[u8]) -> Result<Vec<Row>, SelectError> {
    let m = VALUES_PATH;
    if !u64::try_from(bytes.len()).is_ok_and(|n| n <= MAX_VALUES_BYTES) {
        return Err(SelectError::Limit { member: m.to_string(), what: "member_size" });
    }
    let v = parse_json(m, bytes)?;
    if canonical(m, &v)? != bytes {
        return Err(bad(m, "non_canonical", "not in RFC 8785 canonical form"));
    }
    let CValue::Arr(items) = &v else { return Err(bad(m, "shape", "not an array")) };
    if items.len() > MAX_VALUES {
        return Err(SelectError::Limit { member: m.to_string(), what: "values" });
    }
    let mut rows: Vec<Row> = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let o = as_obj(m, item, &format!("row {i}"))?;
        if o.keys().ne(["digest", "element", "entry", "stage"].iter()) {
            return Err(bad(m, "shape", format!("row {i}: the members are not digest, element, entry and stage")));
        }
        let uuid = |key: &str| {
            let s = get_str(m, o, key, "shape")?;
            if is_uuid(s) {
                Ok(s.to_string())
            } else {
                Err(bad(m, "shape", format!("row {i}: {key} is not a UUID")))
            }
        };
        let row = Row {
            element: uuid("element")?,
            stage: uuid("stage")?,
            entry: get_digest(m, o, "entry", "shape")?,
            digest: get_digest(m, o, "digest", "shape")?,
        };
        let key = |r: &Row| (r.element.clone(), r.stage.clone(), r.entry);
        if rows.last().is_some_and(|last| key(last) >= key(&row)) {
            return Err(bad(m, "order", format!("row {i}: not after the row before it")));
        }
        rows.push(row);
    }
    Ok(rows)
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        })
}

// ------------------------------------------------------------------ the journal

/// Why the events of an entry cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gone {
    /// They are not in the package.
    Missing,
    /// They are not those of the commitment.
    Changed,
}

/// `[{"body", "type"}]` of an entry of a command, if the package has them as they were committed; `None` for another
/// kind of entry.
fn events_of(index: usize, line: &Obj) -> Result<Option<Result<Vec<Obj>, Gone>>, SelectError> {
    let m = SEGMENT_PATH;
    let h = as_obj(m, get(m, line, "header", "shape")?, "header")?;
    let Some(command) = h.get("command") else { return Ok(None) };
    let commit = get_digest(m, as_obj(m, command, "command")?, "events_commit", "shape")?;
    let Some(CValue::Obj(payload)) = line.get("payload") else { return Ok(Some(Err(Gone::Missing))) };
    let salt = match payload.get("salts") {
        Some(CValue::Obj(s)) => s.get("events"),
        _ => None,
    };
    let (Some(events), Some(CValue::Str(salt))) = (payload.get("events"), salt) else {
        return Ok(Some(Err(Gone::Missing)));
    };
    let Some(salt) = parse_salt(salt) else { return Ok(Some(Err(Gone::Changed))) };
    if sha256(&[&salt[..], &canonical(m, events)?].concat()) != commit {
        return Ok(Some(Err(Gone::Changed)));
    }
    let CValue::Arr(events) = events else {
        return Err(bad(m, "shape", format!("line {index}: events: not an array")));
    };
    let mut out = Vec::with_capacity(events.len());
    for e in events {
        let e = as_obj(m, e, "event")?;
        if e.keys().ne(["body", "type"].iter()) {
            return Err(bad(m, "shape", format!("line {index}: an event has other members than body and type")));
        }
        get_str(m, e, "type", "shape")?;
        out.push(e.clone());
    }
    Ok(Some(Ok(out)))
}

fn text<'a>(o: &'a Obj, key: &str) -> Option<&'a str> {
    match o.get(key) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

fn object<'a>(o: &'a Obj, key: &str) -> Option<&'a Obj> {
    match o.get(key) {
        Some(CValue::Obj(x)) => Some(x),
        _ => None,
    }
}

fn body_of<'a>(event: &'a Obj, kind: &str) -> Option<&'a Obj> {
    (text(event, "type") == Some(kind)).then(|| object(event, "body")).flatten()
}

/// Where a slot is set, by line and event of the line, and the digest it is set to.
struct SlotSet {
    at: (usize, usize),
    digest: Option<String>,
}

/// Every `(element, stage, digest)` that an event sets, whatever its type calls it.
fn slots_of(event: &Obj) -> Vec<(&str, &str, Option<&str>)> {
    let Some(body) = object(event, "body") else { return Vec::new() };
    let one = |element: &str| match (text(body, element), text(body, "stage")) {
        (Some(e), Some(s)) => vec![(e, s, text(body, "digest"))],
        _ => Vec::new(),
    };
    match text(event, "type") {
        Some(ELEMENT_SLOT_SET) => one("element"),
        Some(FEATURE_FITTED | POINT_SET_CREATED) => one("id"),
        Some(RUN_STAGE_OPENED) => {
            let (Some(stage), Some(CValue::Arr(shared))) = (text(body, "id"), body.get("shared")) else {
                return Vec::new();
            };
            let objects = shared.iter().filter_map(|s| if let CValue::Obj(s) = s { Some(s) } else { None });
            objects.filter_map(|s| Some((text(s, "element")?, stage, text(s, "digest")))).collect()
        }
        _ => Vec::new(),
    }
}

/// What is kept of the segment: not the entries, which can be large, but where to find them.
struct Segment<'a> {
    lines: Vec<&'a [u8]>,
    by_hash: BTreeMap<Digest, usize>,
    /// For each point set the lines that make it, with the digest that the event says.
    points: BTreeMap<String, Vec<(usize, String)>>,
    /// For each element and stage where its slot is set, in the order of the stream.
    slots: BTreeMap<(String, String), Vec<SlotSet>>,
    hashes: Vec<Digest>,
    /// The commands whose events cannot be read.
    unread: Vec<(usize, Gone)>,
}

impl<'a> Segment<'a> {
    fn new(bytes: &'a [u8]) -> Result<Segment<'a>, SelectError> {
        let m = SEGMENT_PATH;
        let mut s = Segment {
            lines: lines(bytes)?,
            by_hash: BTreeMap::new(),
            points: BTreeMap::new(),
            slots: BTreeMap::new(),
            hashes: Vec::new(),
            unread: Vec::new(),
        };
        for (i, line) in s.lines.iter().enumerate() {
            let (hash, o) = checked_line(i, line)?;
            if s.by_hash.insert(hash, i).is_some() {
                return Err(bad(m, "duplicate_entry_hash", format!("line {i}: {hash}")));
            }
            s.hashes.push(hash);
            let events = match events_of(i, &o)? {
                None => continue,
                Some(Err(gone)) => {
                    s.unread.push((i, gone));
                    continue;
                }
                Some(Ok(events)) => events,
            };
            for (n, e) in events.iter().enumerate() {
                if let Some((id, b)) = body_of(e, POINT_SET_CREATED).and_then(|b| Some((text(b, "id")?, b))) {
                    let digest = text(b, "digest").unwrap_or_default().to_string();
                    s.points.entry(id.to_string()).or_default().push((i, digest));
                }
                for (element, stage, digest) in slots_of(e) {
                    let set = SlotSet { at: (i, n), digest: digest.map(str::to_string) };
                    s.slots.entry((element.to_string(), stage.to_string())).or_default().push(set);
                }
            }
        }
        Ok(s)
    }

    /// The entry in a line that was checked before.
    fn entry(&self, index: usize) -> Result<(Obj, Result<Vec<Obj>, Gone>), SelectError> {
        let line = self.lines.get(index).copied().unwrap_or_default();
        let (_, o) = checked_line(index, line)?;
        let events = events_of(index, &o)?.unwrap_or(Ok(Vec::new()));
        Ok((o, events))
    }

    /// The entry that gives the element of `row`, made in the line `index`, the value it has at the end of the segment,
    /// if that is another one.
    fn later(&self, index: usize, row: &Row) -> Option<Digest> {
        let last = self.slots.get(&(row.element.clone(), row.stage.clone()))?.last()?;
        let other = last.at.0 >= index && last.digest.as_deref() != Some(row.digest.as_str());
        other.then(|| self.hashes.get(last.at.0).copied()).flatten()
    }

    /// The first later entry that cannot be read; one that was changed before one that is missing.
    fn later_unread(&self, index: usize) -> Option<Reason> {
        let of = |kind: Gone| self.unread.iter().find(|(i, gone)| *i > index && *gone == kind);
        let (i, gone) = of(Gone::Changed).or_else(|| of(Gone::Missing))?;
        Some(Reason::LaterUnread { entry: *self.hashes.get(*i)?, changed: *gone == Gone::Changed })
    }

    /// The value of the point set that the fit in the line `before` names.
    fn points(&self, element: &str, digest: &str, before: usize) -> Result<Result<CValue, Stop>, SelectError> {
        let made = self.points.get(element).map(Vec::as_slice).unwrap_or_default();
        // The latest one with the digest that the fit names, so that a point set of the same ID elsewhere does not count.
        let mut earlier = made.iter().rev().filter(|(i, _)| *i < before);
        let last = earlier.clone().next();
        let Some(&(index, _)) = earlier.find(|(_, d)| d == digest).or(last) else {
            // Points that are made after the value are not those it was calculated from.
            let after = !made.is_empty();
            let missing = Stop::Cannot(Reason::PointsMissing);
            return Ok(Err(if after { contradiction("input: the points were made later") } else { missing }));
        };
        let (_, events) = self.entry(index)?;
        let events = events.unwrap_or_default();
        let of_it =
            || events.iter().filter_map(|e| body_of(e, POINT_SET_CREATED)).filter(|b| text(b, "id") == Some(element));
        let body = of_it().find(|b| text(b, "digest") == Some(digest)).or_else(|| of_it().next());
        let Some(value) = body.and_then(|b| b.get("value")) else {
            return Ok(Err(Stop::Cannot(Reason::PointsMissing)));
        };
        if sha256(&canonical(SEGMENT_PATH, value)?).as_str() == digest {
            return Ok(Ok(value.clone()));
        }
        // The element may have got other points in between, in a way that is not read here.
        let changed = self
            .slots
            .iter()
            .filter(|((e, _), _)| e == element)
            .any(|(_, sets)| sets.iter().any(|s| s.at.0 > index && s.at.0 < before));
        Ok(Err(if changed {
            Stop::Cannot(Reason::PointsMissing)
        } else {
            contradiction("input: these are other points")
        }))
    }
}

// ------------------------------------------------------------------ the call

fn exactly(o: &Obj, keys: &[&str], at: &str) -> Result<(), Stop> {
    if let Some(k) = o.keys().find(|k| !keys.contains(&k.as_str())) {
        return Err(if MORE_THAN_A_CALL.contains(&k.as_str()) {
            Stop::Cannot(Reason::MoreThanACall(format!("{at}{k}")))
        } else {
            newer(&format!("{at}{k}"))
        });
    }
    match keys.iter().find(|k| !o.contains_key(**k)) {
        None => Ok(()),
        Some(k) => Err(newer(&format!("{at}{k} is not there"))),
    }
}

fn number(o: &Obj, key: &str) -> Result<f64, Stop> {
    match o.get(key) {
        Some(CValue::Num(x)) if x.is_finite() => Ok(*x),
        _ => Err(newer(&format!("{key} is not a number"))),
    }
}

/// A number as its bits. Canonical JSON has no `-0`, and neither have the inputs of the kernel.
fn bits(x: f64) -> CValue {
    CValue::Str(format!("{:016x}", (x + 0.0).to_bits()))
}

fn vector(o: &Obj, key: &str) -> Result<CValue, Stop> {
    match o.get(key) {
        Some(CValue::Arr(v)) if v.len() == 3 => v
            .iter()
            .map(|x| match x {
                CValue::Num(x) if x.is_finite() => Ok(bits(*x)),
                _ => Err(newer(&format!("{key} is not three numbers"))),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(CValue::Arr),
        _ => Err(newer(&format!("{key} is not three numbers"))),
    }
}

/// A whole number from 0 to 2^53.
fn whole(x: f64) -> Option<u64> {
    // In that range the conversion is exact.
    (x >= 0.0 && x.fract() == 0.0 && x <= 9_007_199_254_740_992.0).then_some(x as u64)
}

fn part<'a>(o: &'a Obj, key: &str) -> Result<&'a Obj, Stop> {
    object(o, key).ok_or_else(|| newer(&format!("{key} is not an object")))
}

/// The settings of a torus (`params.radii`), of a paraboloid (`params.dish`) and of a cone in its smallest zone
/// (`params.half_angle`). The kernel's call has no place for them
/// and works with none given, so only a value without any comes from that one call.
fn settings(params: &Obj) -> Result<(), Stop> {
    if params.get("half_angle").is_some_and(|v| *v != CValue::Null) {
        return Err(Stop::Cannot(Reason::MoreThanACall("params.half_angle".into())));
    }
    for (key, keys) in [("radii", &["major_r", "minor_r"][..]), ("dish", &["axis", "focal", "focal_cond_limit"][..])] {
        if !params.contains_key(key) {
            continue;
        }
        let at = format!("params.{key}");
        let o = part(params, key)?;
        exactly(o, keys, &format!("{at}."))?;
        for (name, value) in o {
            let as_in_the_call = match name.as_str() {
                "focal_cond_limit" => number(o, name)? == FOCAL_COND_LIMIT,
                _ => *value == CValue::Null,
            };
            if !as_in_the_call {
                return Err(Stop::Cannot(Reason::MoreThanACall(format!("{at}.{name}"))));
            }
        }
    }
    Ok(())
}

/// `fit-params@1` from the `params` of a value.
///
/// # Errors
/// What is not known, or not part of one call.
fn params_bytes(params: &Obj) -> Result<Vec<u8>, Stop> {
    settings(params)?;
    let mut keys = vec!["constraints", "method", "nlls", "thresholds", "weights"];
    keys.extend(["dish", "half_angle", "radii"].into_iter().filter(|k| params.contains_key(*k)));
    exactly(params, &keys, "params.")?;
    match params.get("weights") {
        Some(CValue::Str(w)) if w == "uniform" => {}
        Some(CValue::Arr(_)) => return Err(Stop::Cannot(Reason::MoreThanACall("params.weights".into()))),
        _ => return Err(newer("params.weights")),
    }
    let mut constraints = Obj::new();
    for (key, value) in part(params, "constraints")? {
        let given = part(params, "constraints")?;
        let (name, value) = match key.as_str() {
            "direction" => ("fixed_axis_direction", vector(given, key)?),
            "near" => ("near_axis_direction", vector(given, key)?),
            "radius" => ("fixed_radius", bits(number(given, key)?)),
            "plane" => {
                let CValue::Obj(plane) = value else { return Err(newer("params.constraints.plane")) };
                exactly(plane, &["normal", "point"], "params.constraints.plane.")?;
                let members = [("n", vector(plane, "normal")?), ("p", vector(plane, "point")?)];
                ("projection_plane", CValue::Obj(members.map(|(k, v)| (k.to_string(), v)).into()))
            }
            _ => return Err(newer(&format!("params.constraints.{key}"))),
        };
        constraints.insert(name.to_string(), value);
    }
    let numbers = |at: &str, keys: &[&str]| -> Result<Obj, Stop> {
        let o = part(params, at)?;
        keys.iter().map(|k| Ok(((*k).to_string(), bits(number(o, k)?)))).collect()
    };
    let nlls = part(params, "nlls")?;
    let solver = ["cond_limit", "lm_tau", "max_iter", "method", "rank_tol", "tol_cost", "tol_grad", "tol_step"];
    exactly(nlls, &solver, "params.nlls.")?;
    let mut of_solver = numbers("nlls", &["cond_limit", "lm_tau", "rank_tol", "tol_cost", "tol_grad", "tol_step"])?;
    let most = whole(number(nlls, "max_iter")?).ok_or_else(|| newer("params.nlls.max_iter"))?;
    of_solver.insert("max_iter".into(), CValue::Str(most.to_string()));
    let method = text(nlls, "method").ok_or_else(|| newer("params.nlls.method"))?;
    of_solver.insert("method".into(), CValue::Str(method.to_string()));
    let limits = ["cond_max", "eig_ratio_max", "min_coverage", "planarity_ratio_min", "rank_tol"];
    exactly(part(params, "thresholds")?, &limits, "params.thresholds.")?;
    let all: Obj = [
        ("constraints", CValue::Obj(constraints)),
        ("nlls", CValue::Obj(of_solver)),
        ("schema", CValue::Str("fit-params@1".into())),
        ("thresholds", CValue::Obj(numbers("thresholds", &limits)?)),
        ("weights", CValue::Str("uniform".into())),
    ]
    .map(|(k, v)| (k.to_string(), v))
    .into();
    canonical(SEGMENT_PATH, &CValue::Obj(all)).map_err(|_| newer("params"))
}

/// What the application did beside the kernel (`KRN.LSQ.CMD`): in version 2 it put the plane of a fit without a plane point
/// at the height of the points. The parameters of the value have that plane, so the call is the same. A value without
/// `rules` is older.
fn rules(value: &Obj) -> Result<(), Stop> {
    let Some(rules) = value.get("rules") else { return Ok(()) };
    let CValue::Obj(rules) = rules else { return Err(newer("rules")) };
    if let Some(key) = rules.keys().find(|k| !["plane_point", "version"].contains(&k.as_str())) {
        return Err(newer(&format!("rules.{key}")));
    }
    if number(rules, "version")? != 2.0 {
        return Err(newer("rules.version"));
    }
    match rules.get("plane_point") {
        None => Ok(()),
        Some(CValue::Str(s)) if s == "given" || s == "points" => Ok(()),
        Some(_) => Err(newer("rules.plane_point")),
    }
}

/// `points@1` from the value of a point set.
fn points_bytes(value: &CValue) -> Result<Vec<u8>, Stop> {
    let CValue::Obj(o) = value else { return Err(newer("points")) };
    exactly(o, &["frame", "kind", "points"], "points.")?;
    let (Some("point_set"), Some(_), Some(CValue::Arr(points))) = (text(o, "kind"), text(o, "frame"), o.get("points"))
    else {
        return Err(newer("points"));
    };
    if points.len() > MAX_POINTS {
        return Err(newer("points: more than a call of the application takes"));
    }
    let mut out = Vec::with_capacity(points.len().saturating_mul(24).saturating_add(16));
    out.extend_from_slice(&POINTS_HEAD);
    out.extend_from_slice(&u64::try_from(points.len()).unwrap_or(u64::MAX).to_le_bytes());
    for p in points {
        let CValue::Arr(p) = p else { return Err(newer("points: a point is not three numbers")) };
        let [CValue::Num(x), CValue::Num(y), CValue::Num(z)] = p.as_slice() else {
            return Err(newer("points: a point is not three numbers"));
        };
        for x in [x, y, z] {
            out.extend_from_slice(&(x + 0.0).to_le_bytes());
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ the comparison

/// Whether what the kernel gave stands at the same place in the value. `whole` are members that are whole numbers; the
/// others are bit patterns.
fn same(at: &str, given: &CValue, value: Option<&CValue>, whole_numbers: &[&str]) -> Result<(), String> {
    let differs = || Err(at.to_string());
    let count = at.rsplit('.').next().is_some_and(|k| whole_numbers.contains(&k));
    match (given, value) {
        (CValue::Obj(g), Some(CValue::Obj(v))) => {
            if let Some(k) = g.keys().find(|k| !v.contains_key(*k)).or_else(|| v.keys().find(|k| !g.contains_key(*k))) {
                return Err(format!("{at}.{k}"));
            }
            g.iter().try_for_each(|(k, x)| same(&format!("{at}.{k}"), x, v.get(k), whole_numbers))
        }
        (CValue::Arr(g), Some(CValue::Arr(v))) => {
            if g.len() != v.len() {
                return differs();
            }
            // The place in a list is named after it, so that `support` stays what the last part says.
            g.iter().zip(v).enumerate().try_for_each(|(i, (x, y))| match same(at, x, Some(y), whole_numbers) {
                Err(e) if e == at => Err(format!("{at}[{i}]")),
                r => r,
            })
        }
        (CValue::Str(g), Some(CValue::Num(v))) => {
            let equal = if count {
                whole(*v).is_some_and(|v| v.to_string() == *g)
            } else {
                g.len() == 16
                    && u64::from_str_radix(g, 16).is_ok_and(|b| (f64::from_bits(b) + 0.0).to_bits() == v.to_bits())
            };
            if equal {
                Ok(())
            } else {
                differs()
            }
        }
        (g, Some(v)) if g == v => Ok(()),
        _ => differs(),
    }
}

/// The first member of `value` that is another one than in the output of the kernel.
fn compare(value: &Obj, output: &[u8]) -> Result<(), Stop> {
    let unreadable = || Stop::Cannot(Reason::Kernel("an output of another form".into()));
    if output.len() > MAX_OUTPUT_BYTES {
        return Err(Stop::Cannot(Reason::Kernel("a much larger output than a fit has".into())));
    }
    let Ok(CValue::Obj(given)) = parse_json(VALUES_PATH, output) else { return Err(unreadable()) };
    let whole_numbers = |key: &str| -> &[&str] {
        match key {
            "stats" => &["n"],
            "diagnostics" => &["iterations", "rank"],
            "certificate" => &["support"],
            _ => &[],
        }
    };
    for key in ["algorithm", "feature", "residuals", "stats", "diagnostics", "certificate"] {
        let g = given.get(key).ok_or_else(unreadable)?;
        // Least-squares values do not have it. The digest covers it all the same.
        if key == "certificate" && !value.contains_key(key) {
            continue;
        }
        same(key, g, value.get(key), whole_numbers(key)).map_err(Stop::Other)?;
    }
    if text(value, "output_digest") != Some(sha256(output).as_str()) {
        return Err(Stop::Other("output_digest".into()));
    }
    Ok(())
}

// ------------------------------------------------------------------ all of it

/// The call behind a row, with the value; what does not fit together stops it.
fn call_of(
    segment: &Segment<'_>,
    index: usize,
    row: &Row,
    name: &mut Option<String>,
) -> Result<Result<(Call, Obj), Stop>, SelectError> {
    let m = SEGMENT_PATH;
    let (line, events) = segment.entry(index)?;
    let Ok(events) = events else { return Ok(Err(Stop::Cannot(Reason::EventsUnread))) };
    let made: Vec<&Obj> = events
        .iter()
        .filter_map(|e| body_of(e, FEATURE_FITTED))
        .filter(|b| text(b, "id") == Some(&row.element) && text(b, "stage") == Some(&row.stage))
        .collect();
    let [body] = made.as_slice() else { return Ok(Err(contradiction("entry: it does not make this value"))) };
    *name = text(body, "name").map(str::to_string);
    let said = text(body, "digest");
    let Some(CValue::Obj(value)) = body.get("value") else { return Ok(Err(newer("value"))) };
    let digest = sha256(&canonical(m, &CValue::Obj(value.clone()))?);
    if said != Some(digest.as_str()) || digest != row.digest {
        return Ok(Err(contradiction("digest")));
    }
    let header = as_obj(m, get(m, &line, "header", "shape")?, "header")?;
    Ok(call_from(segment, index, value, header)?.map(|c| (c, value.clone())))
}

fn call_from(
    segment: &Segment<'_>,
    index: usize,
    value: &Obj,
    header: &Obj,
) -> Result<Result<Call, Stop>, SelectError> {
    let m = SEGMENT_PATH;
    let kernel = attested_kernel(m, header)?;
    // Two layers of `Result`: a package that cannot be read, and a value about which something can be said.
    macro_rules! say {
        ($e:expr) => {
            match $e {
                Ok(x) => x,
                Err(stop) => return Ok(Err(stop)),
            }
        };
    }
    for key in value.keys().map(String::as_str) {
        if MORE_THAN_A_CALL.contains(&key) {
            return Ok(Err(Stop::Cannot(Reason::MoreThanACall(key.to_string()))));
        }
        if !READ.contains(&key) && !NOT_OF_THE_KERNEL.contains(&key) {
            return Ok(Err(newer(key)));
        }
    }
    say!(rules(value));
    let algorithm = say!(text(value, "algorithm").ok_or_else(|| newer("algorithm")));
    if !is_algorithm_id(algorithm) {
        return Ok(Err(newer("algorithm")));
    }
    let params = say!(part(value, "params"));
    let encoded = say!(params_bytes(params));
    let digest = sha256(&canonical(SEGMENT_PATH, &CValue::Obj(params.clone()))?);
    if text(value, "params_digest") != Some(digest.as_str()) {
        return Ok(Err(contradiction("params_digest")));
    }
    let seed = match value.get("seed") {
        Some(CValue::Null) => None,
        Some(CValue::Num(x)) => Some(say!(whole(*x).ok_or_else(|| newer("seed")))),
        _ => return Ok(Err(newer("seed"))),
    };
    let input = say!(part(value, "input"));
    say!(exactly(input, &["digest", "element"], "input."));
    let (Some(element), Some(digest)) = (text(input, "element"), text(input, "digest")) else {
        return Ok(Err(newer("input")));
    };
    let points = say!(segment.points(element, digest, index)?);
    let input = say!(points_bytes(&points));
    Ok(Ok(Call { algorithm: algorithm.to_string(), params: encoded, seed, input, kernel }))
}

/// Says of each row whether the kernel calculates the value again.
///
/// # Errors
/// The rows or the segment are malformed. No value is judged then.
pub fn judge(rows: &[u8], segment: &[u8], kernel: &mut dyn Kernel) -> Result<Judgement, SelectError> {
    let rows = parse_rows(rows)?;
    let segment = Segment::new(segment)?;
    let mut values = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(&index) = segment.by_hash.get(&row.entry) else {
            values.push(Judged { row, name: None, answer: Answer::Cannot(Reason::EntryMissing), later: None });
            continue;
        };
        if kernel.over() {
            let later = segment.later(index, &row);
            values.push(Judged { row, name: None, answer: Answer::Cannot(Reason::Late), later });
            continue;
        }
        let mut name = None;
        let answer = match call_of(&segment, index, &row, &mut name)? {
            Ok((call, value)) => match kernel.output(&call) {
                Ok(output) => compare(&value, &output).map(|()| value),
                Err(why) => Err(Stop::Cannot(why)),
            },
            Err(stop) => Err(stop),
        };
        let answer = match answer {
            Ok(value) => Answer::Same {
                unchecked: value.into_keys().filter(|k| NOT_OF_THE_KERNEL.contains(&k.as_str())).collect(),
            },
            Err(Stop::Other(what)) => Answer::Other { what },
            Err(Stop::Contradiction(what)) => Answer::Contradiction { what },
            Err(Stop::Cannot(reason)) => Answer::Cannot(reason),
        };
        let later = segment.later(index, &row);
        // What the project says about it at the end is not known.
        let answer = match (answer, segment.later_unread(index)) {
            (Answer::Same { .. }, Some(reason)) if later.is_none() => Answer::Cannot(reason),
            (answer, _) => answer,
        };
        values.push(Judged { row, name, answer, later });
    }
    Ok(Judgement { values, until: segment.hashes.last().copied(), unread: segment.unread.len() })
}
