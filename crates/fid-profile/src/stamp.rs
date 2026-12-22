//! Which profile governed a record (spec node `TRUST.PROFILE.GATE.STAMP`).
//!
//! - [`stamp`]: the active profile as a package embeds it (`profile/profile.json`).
//! - [`session_digest`]: the digest for the header of a journal session.
//! - [`digest_at`] and [`check_consistency`]: what a journal says of the profile at each entry.
//!
//! In a journal the active profile follows from the entries of `main` in their order (`TRUST.PROFILE.SELECT`): Lean at
//! the beginning, then whatever each `sign.set_profile@1` set. A session header only repeats it. So a header counts as
//! wrong if it disagrees with what came before, in its own session or an earlier one of the same journal.
//!
//! This crate links no CORE crate. [`read_entries`] reads the lines of a journal segment as a package holds them.

use crate::defs::{ProfileError, ProfileName};
use crate::query::{ProfileQuery, ProfileSnapshot};
use fid_trust_canon::{digest_canonical, parse, Value};
use fid_types::Digest;
use std::fmt;

/// The code of [`StampError::Mismatch`].
pub const STAMP_MISMATCH: &str = "profile.stamp_mismatch";
/// The only branch on which a profile can be set.
const MAIN: &str = "main";
const SET_PROFILE: &str = "sign.set_profile";
const PROFILE_SET: &str = "ProfileSet";

/// A refusal of this module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StampError {
    /// `profile.stamp_mismatch`: at `seq`, or in the stamp itself, a recorded digest is not the one in force.
    Mismatch(Box<Mismatch>),
    /// The active profile cannot be read.
    Profile(ProfileError),
    /// `profile.malformed`: this line, counted from 1, is no journal entry, or its number is not above the one before.
    Entry { line: usize },
}

/// What [`StampError::Mismatch`] found; `seq` is the entry of the journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mismatch {
    pub seq: Option<u64>,
    pub recorded: Digest,
    pub in_force: Digest,
}

impl StampError {
    fn mismatch(seq: Option<u64>, recorded: Digest, in_force: Digest) -> Self {
        StampError::Mismatch(Box::new(Mismatch { seq, recorded, in_force }))
    }

    pub fn code(&self) -> &'static str {
        match self {
            StampError::Mismatch(_) => STAMP_MISMATCH,
            StampError::Profile(e) => e.code(),
            StampError::Entry { .. } => "profile.malformed",
        }
    }
}

impl fmt::Display for StampError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StampError::Mismatch(m) => {
                let place = m.seq.map_or_else(|| "the document".to_string(), |s| format!("entry {s}"));
                write!(f, "{STAMP_MISMATCH}: {place} has {}, but {} is in force", m.recorded, m.in_force)
            }
            StampError::Profile(e) => write!(f, "{e}"),
            StampError::Entry { line } => write!(f, "profile.malformed: line {line} is no journal entry in its order"),
        }
    }
}

impl std::error::Error for StampError {}

/// The active profile for a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileStamp {
    pub name: ProfileName,
    /// SHA-256 of `document`.
    pub digest: Digest,
    /// RFC 8785 canonical JSON.
    pub document: Vec<u8>,
}

/// REQ-TRUST.PROFILE.GATE.STAMP-002.
pub fn stamp(query: &dyn ProfileQuery) -> Result<ProfileStamp, StampError> {
    let active = query.active().map_err(StampError::Profile)?;
    let in_force = checked_digest(&active)?;
    Ok(ProfileStamp { name: active.name(), digest: in_force, document: active.canonical_bytes().to_vec() })
}

/// The digest for the header of a session that starts now (REQ-TRUST.PROFILE.GATE.STAMP-001).
pub fn session_digest(query: &dyn ProfileQuery) -> Result<Digest, StampError> {
    checked_digest(&query.active().map_err(StampError::Profile)?)
}

fn checked_digest(active: &ProfileSnapshot) -> Result<Digest, StampError> {
    let of_document = digest_canonical(active.canonical_bytes());
    if of_document != active.digest() {
        return Err(StampError::mismatch(None, active.digest(), of_document));
    }
    Ok(of_document)
}

/// What an entry says of the profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Says {
    /// A session header, with the digest if it has one. Headers from before the field have none.
    Session(Option<Digest>),
    /// `sign.set_profile@1` on `main`, with the digest that it set; `None` if the content of the entry was removed.
    Set(Option<Digest>),
}

/// One entry that says something of the profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StampEntry {
    pub seq: u64,
    pub says: Says,
}

/// The entries that say something of the profile, from the lines `{"header": …, "payload": …}` of a segment. The
/// entries are not verified here: that is the work of the chain check.
pub fn read_entries(segment: &[u8]) -> Result<Vec<StampEntry>, StampError> {
    let mut entries = Vec::new();
    let mut last = 0;
    for (i, line) in segment.split(|b| *b == b'\n').enumerate().filter(|(_, l)| !l.is_empty()) {
        let bad = StampError::Entry { line: i + 1 };
        let entry = parse(line).map_err(|_| bad.clone())?;
        let (seq, says) = read_entry(&entry).ok_or_else(|| bad.clone())?;
        if seq <= last {
            return Err(bad);
        }
        last = seq;
        entries.extend(says.map(|says| StampEntry { seq, says }));
    }
    Ok(entries)
}

fn at<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(o) => o.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    match at(v, key) {
        Some(Value::String(s)) => Some(s),
        _ => None,
    }
}

/// `None` if this is no entry. The digests that are there have to be digests.
fn read_entry(entry: &Value) -> Option<(u64, Option<Says>)> {
    let header = at(entry, "header")?;
    let seq = text(header, "seq")?.parse().ok()?;
    let says = match text(header, "kind")? {
        "session_header" => match at(at(header, "session")?, "profile_digest") {
            None => Some(Says::Session(None)),
            Some(Value::String(d)) => Some(Says::Session(Some(Digest::parse(d).ok()?))),
            Some(_) => return None,
        },
        "command" => {
            let command = at(header, "command")?;
            let sets = text(command, "id")? == SET_PROFILE && at(command, "major") == Some(&Value::Number(1.0));
            // Setting the active profile again changes nothing and has no event.
            match sets && text(header, "branch")? == MAIN {
                true => read_set(at(entry, "payload"))?,
                false => None,
            }
        }
        _ => None,
    };
    Some((seq, says))
}

fn read_set(payload: Option<&Value>) -> Option<Option<Says>> {
    let Some(events) = payload.and_then(|p| at(p, "events")) else { return Some(Some(Says::Set(None))) };
    let Value::Array(events) = events else { return None };
    let Some(set) = events.iter().find(|e| text(e, "type") == Some(PROFILE_SET)) else { return Some(None) };
    let digest = Digest::parse(text(at(set, "body")?, "new_digest")?).ok()?;
    Some(Some(Says::Set(Some(digest))))
}

/// The digest in force at `seq`: that of the latest header or `sign.set_profile@1` at or before it
/// (REQ-TRUST.PROFILE.GATE.STAMP-003). `None` if no entry says it: a journal without the field in its headers, or one
/// whose latest change has lost its content.
///
/// A header is believed here. [`check_consistency`] says whether the headers can be.
pub fn digest_at(entries: &[StampEntry], seq: u64) -> Option<Digest> {
    entries.iter().take_while(|e| e.seq <= seq).fold(None, |known, e| match e.says {
        Says::Session(digest) => digest.or(known),
        Says::Set(digest) => digest,
    })
}

/// Where `entries` begin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// With the first entry of the journal, when Lean is active.
    Genesis,
    /// Later, as in the segment of a package. Nothing is known before the first entry that says it.
    Segment,
}

/// Checks each session header against what the entries before it imply (REQ-TRUST.PROFILE.GATE.STAMP-004). The first
/// that disagrees is reported.
pub fn check_consistency(entries: &[StampEntry], start: Start) -> Result<(), StampError> {
    let mut known = match start {
        Start::Genesis => Some(ProfileSnapshot::builtin(ProfileName::Lean).map_err(StampError::Profile)?.digest()),
        Start::Segment => None,
    };
    for e in entries {
        match e.says {
            Says::Set(digest) => known = digest,
            Says::Session(None) => {}
            Says::Session(Some(recorded)) => match known {
                Some(in_force) if in_force != recorded => {
                    return Err(StampError::mismatch(Some(e.seq), recorded, in_force))
                }
                _ => known = Some(recorded),
            },
        }
    }
    Ok(())
}
