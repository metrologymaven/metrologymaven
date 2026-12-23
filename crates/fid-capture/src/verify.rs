//! `VIZ.CAPTURE.VIDEO.VERIFY`: does the stored media of a recording still hash to what its journal
//! entries say? The chain is checked first; without it no entry can vouch for a file.
use fid_canon::CValue as V;
use fid_journal::{Field, HeaderBody, Journal, JournalError};
use fid_store::{cas::CasError, Store};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// The commands whose entries attach a segment, by ID without the major version.
const ATTACH: [&str; 2] = ["capture.attach_segment", "capture.attach_track_segment"];
/// Most missing numbers that are listed, all sources together: 11 days of ten-second segments.
const MAX_GAPS: usize = 100_000;
/// The command that makes a video of its own.
const ANIMATION: &str = "capture.render_animation";
/// The command whose entry lists what a recording lost.
const STOP: &str = "capture.stop_recording";
/// Source of a view-track segment, whose entry names a viewport instead.
const TRACK: &str = "view_track";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyError {
    UnknownRecording,
    /// The journal or the store could not be read, which says nothing about the media.
    Storage(String),
}

fn text(s: &str) -> V {
    V::Str(s.to_owned())
}
fn row<const N: usize>(fields: [(&str, V); N]) -> V {
    V::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// One attached segment: what the entry says is stored.
struct Attached {
    segment: Option<Digest>,
    /// Outer `None`: this kind of segment has no manifest of its own.
    manifest: Option<Option<Digest>>,
}

/// The report of one recording: `chain`, `segments` by source and sequence number, `gaps`.
pub fn verify_recording(store: &Store, stream: &str, recording: &str) -> Result<V, VerifyError> {
    let mut found: BTreeMap<(String, u32), Vec<Attached>> = BTreeMap::new();
    // An animation says in its own entry which segments it made, so one that was never attached
    // shows as a gap, the last one too.
    let mut made: BTreeSet<(String, u32)> = BTreeSet::new();
    let read = Journal::visit_verified_store(store, stream, |entry| {
        if matches!(&entry.header().body, HeaderBody::Command(c) if ATTACH.contains(&c.id.as_str())) {
            if let Some(V::Obj(args)) = entry.payload().values.get(&Field::Args) {
                if let Some((key, attached)) = attached(args, recording) {
                    found.entry(key).or_default().push(attached);
                }
            }
        }
        if matches!(&entry.header().body, HeaderBody::Command(c) if [ANIMATION, STOP].contains(&c.id.as_str())) {
            if let Some(V::Arr(events)) = entry.payload().values.get(&Field::Events) {
                made.extend(events.iter().filter_map(|e| segments_of(e, recording)).flatten());
            }
        }
        Ok::<(), std::convert::Infallible>(())
    });
    match read {
        Ok(Ok(())) => {}
        Err(JournalError::AppendFailed(e) | JournalError::NotSaved(e)) => return Err(VerifyError::Storage(e)),
        Err(_) => {
            return Ok(row([("chain", text("chain_invalid")), ("segments", V::Arr(vec![])), ("gaps", V::Arr(vec![]))]))
        }
    }
    if found.is_empty() && made.is_empty() {
        return Err(VerifyError::UnknownRecording);
    }
    let mut segments = vec![];
    let mut seen: BTreeMap<&str, BTreeSet<u32>> = BTreeMap::new();
    for ((source, seq), all) in &found {
        seen.entry(source.as_str()).or_default().insert(*seq);
        for a in all {
            let mut r = BTreeMap::from([
                ("source".to_owned(), text(source)),
                ("seq".to_owned(), V::Num(f64::from(*seq))),
                ("segment".to_owned(), text(check(store, a.segment.as_ref())?)),
            ]);
            if let Some(m) = &a.manifest {
                r.insert("manifest".into(), text(check(store, m.as_ref())?));
            }
            segments.push(V::Obj(r));
        }
    }
    for (source, _) in &made {
        seen.entry(source.as_str()).or_default();
    }
    let mut gaps = vec![];
    for (source, seqs) in seen {
        let mut next = 0;
        for &seq in &seqs {
            if seq.saturating_sub(next) as usize > MAX_GAPS - gaps.len() {
                return Err(VerifyError::Storage(format!("segment numbers jump from {next} to {seq}")));
            }
            gaps.extend((next..seq).map(|s| row([("source", text(source)), ("seq", V::Num(f64::from(s)))])));
            next = seq.saturating_add(1);
        }
        let last = made.iter().filter(|(s, seq)| s == source && *seq >= next);
        gaps.extend(
            last.take(MAX_GAPS - gaps.len())
                .map(|(_, seq)| row([("source", text(source)), ("seq", V::Num(f64::from(*seq)))])),
        );
    }
    Ok(row([("chain", text("ok")), ("segments", V::Arr(segments)), ("gaps", V::Arr(gaps))]))
}

/// Source and number of the segments that an entry says were made, when it is of this recording.
fn segments_of(event: &V, recording: &str) -> Option<Vec<(String, u32)>> {
    let V::Obj(event) = event else { return None };
    let V::Obj(body) = event.get("body")? else { return None };
    if body.get("recording_id") != Some(&text(recording)) {
        return None;
    }
    // The stop of a recording lists the attached segments as plain digests, and the lost ones here.
    if let Some(V::Arr(missing)) = body.get("missing") {
        let named = |m: &V| {
            let V::Obj(m) = m else { return None };
            let Some(V::Str(source)) = m.get("source") else { return None };
            Some((source.clone(), seq_of(m)?))
        };
        return Some(missing.iter().filter_map(named).collect());
    }
    let V::Arr(segments) = body.get("segments")? else { return None };
    let number = |s: &V| if let V::Obj(s) = s { seq_of(s) } else { None };
    Some(segments.iter().filter_map(number).map(|n| ("animation".to_owned(), n)).collect())
}
fn seq_of(args: &BTreeMap<String, V>) -> Option<u32> {
    match args.get("seq") {
        Some(V::Num(n)) if *n >= 0. && *n <= f64::from(u32::MAX) && n.fract() == 0. => Some(*n as u32),
        _ => None,
    }
}

fn attached(args: &BTreeMap<String, V>, recording: &str) -> Option<((String, u32), Attached)> {
    let get = |k: &str| if let Some(V::Str(s)) = args.get(k) { Some(s.as_str()) } else { None };
    if get("recording_id") != Some(recording) {
        return None;
    }
    let seq = seq_of(args)?;
    let source = match (get("source"), get("viewport")) {
        (Some(source), _) => source.to_owned(),
        (None, viewport) => format!("{TRACK}:{}", viewport?),
    };
    let digest = |k: &str| get(k).and_then(|s| Digest::parse(s).ok());
    let manifest = args.contains_key("manifest").then(|| digest("manifest"));
    Some(((source, seq), Attached { segment: digest("segment"), manifest }))
}

/// `ok`, `tampered` (something else is stored there) or `missing`.
fn check(store: &Store, digest: Option<&Digest>) -> Result<&'static str, VerifyError> {
    let Some(digest) = digest else { return Ok("missing") };
    match store.blobs().read_object(digest, u64::MAX) {
        Ok(_) => Ok("ok"),
        Err(CasError::NotFound(_)) => Ok("missing"),
        Err(CasError::Io(e)) => Err(VerifyError::Storage(e.to_string())),
        Err(_) => Ok("tampered"),
    }
}
