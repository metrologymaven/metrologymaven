//! `VIZ.CAPTURE.VIDEO.VERIFY`: does the stored media of a recording still hash to what its journal
//! entries say? The chain is checked first; without it no entry can vouch for a file.
use fid_canon::CValue as V;
use fid_journal::{Field, HeaderBody, Journal, JournalError};
use fid_store::{cas::CasError, Store};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// The commands whose entries attach a segment, by ID without the major version.
const ATTACH: [&str; 2] = ["capture.attach_segment", "capture.attach_track_segment"];
/// Longest run of missing numbers that is listed: 11 days of ten-second segments.
const MAX_GAP: u32 = 100_000;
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
    let read = Journal::visit_verified_store(store, stream, |entry| {
        if matches!(&entry.header.body, HeaderBody::Command(c) if ATTACH.contains(&c.id.as_str())) {
            if let Some(V::Obj(args)) = entry.payload.values.get(&Field::Args) {
                if let Some((key, attached)) = attached(args, recording) {
                    found.entry(key).or_default().push(attached);
                }
            }
        }
        Ok::<(), std::convert::Infallible>(())
    });
    match read {
        Ok(Ok(())) => {}
        Err(JournalError::AppendFailed(e)) => return Err(VerifyError::Storage(e)),
        Err(_) => {
            return Ok(row([("chain", text("chain_invalid")), ("segments", V::Arr(vec![])), ("gaps", V::Arr(vec![]))]))
        }
    }
    if found.is_empty() {
        return Err(VerifyError::UnknownRecording);
    }
    let mut segments = vec![];
    let mut seen: BTreeMap<&str, BTreeSet<u32>> = BTreeMap::new();
    for ((source, seq), all) in &found {
        seen.entry(source).or_default().insert(*seq);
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
    let mut gaps = vec![];
    for (source, seqs) in seen {
        let mut next = 0;
        for &seq in &seqs {
            if seq.saturating_sub(next) > MAX_GAP {
                return Err(VerifyError::Storage(format!("segment numbers jump from {next} to {seq}")));
            }
            gaps.extend((next..seq).map(|s| row([("source", text(source)), ("seq", V::Num(f64::from(s)))])));
            next = seq.saturating_add(1);
        }
    }
    Ok(row([("chain", text("ok")), ("segments", V::Arr(segments)), ("gaps", V::Arr(gaps))]))
}

fn attached(args: &BTreeMap<String, V>, recording: &str) -> Option<((String, u32), Attached)> {
    let get = |k: &str| if let Some(V::Str(s)) = args.get(k) { Some(s.as_str()) } else { None };
    if get("recording_id") != Some(recording) {
        return None;
    }
    let seq = match args.get("seq") {
        Some(V::Num(n)) if *n >= 0. && *n <= f64::from(u32::MAX) && n.fract() == 0. => *n as u32,
        _ => return None,
    };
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
