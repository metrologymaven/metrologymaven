//! Acceptance criteria of spec node TRUST.PKG.CONTENT.JSEG (AC-1 .. AC-4) on the golden journal
//! of `fixtures/journal/golden/make_fixtures.py`, checked with the verifier's own chain walker
//! and hasher, which share no code with this crate.
#![cfg(feature = "export")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_chain::links::{walk_segment_bytes, AnchorCheckpoint, ChainVerdict};
use fid_pkg::content::jseg::{choose, AnchorBytes, EntryPosition, EntryRef, JournalRead, JournalSegment, SourceEntry};
use fid_pkg::PkgError;
use fid_types::Digest;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures");

/// A journal held as parsed lines, recording which sequences were read.
struct Golden {
    entries: Vec<SourceEntry>,
    checkpoints: Vec<AnchorBytes>,
    read: RefCell<Vec<u64>>,
}

fn sha(bytes: &[u8]) -> Digest {
    Digest::from_bytes(digest_bytes(bytes).0)
}

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    let CValue::Obj(o) = v else { panic!("expected an object, got {v:?}") };
    o
}

fn obj_mut(v: &mut CValue) -> &mut BTreeMap<String, CValue> {
    let CValue::Obj(o) = v else { panic!("expected an object") };
    o
}

fn text(v: &CValue, key: &str) -> String {
    let Some(CValue::Str(s)) = obj(v).get(key) else { panic!("{key} is not a string") };
    s.clone()
}

fn load(rel: &str) -> Golden {
    let bytes = std::fs::read(format!("{FIX}/{rel}")).unwrap();
    let entries = bytes
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| {
            let v = parse(l).unwrap();
            SourceEntry {
                header: obj(&v)["header"].clone(),
                payload: obj(&v).get("payload").cloned(),
                redacted: BTreeSet::new(),
            }
        })
        .collect();
    let checkpoints = [10, 40]
        .iter()
        .map(|&seq| {
            let bytes = std::fs::read(format!("{FIX}/journal/golden/small.checkpoints/{seq}.json")).unwrap();
            let head = Digest::parse(&text(&parse(&bytes).unwrap(), "head")).unwrap();
            AnchorBytes { seq, head, bytes }
        })
        .collect();
    Golden { entries, checkpoints, read: RefCell::default() }
}

fn small() -> Golden {
    load("journal/golden/small.jsonl")
}

impl Golden {
    fn hash(&self, seq: usize) -> Digest {
        Digest::parse(&text(&self.entries[seq - 1].header, "hash")).unwrap()
    }

    fn refs(&self, seqs: &[usize]) -> Vec<EntryRef> {
        seqs.iter().map(|&s| EntryRef { record: format!("r-{s}"), entry: self.hash(s) }).collect()
    }
}

impl JournalRead for Golden {
    fn position(&self, entry: &Digest) -> Result<Option<EntryPosition>, PkgError> {
        Ok(self.entries.iter().map(|e| &e.header).find(|h| text(h, "hash") == entry.as_str()).map(|h| EntryPosition {
            stream: text(h, "stream"),
            branch: text(h, "branch"),
            seq: text(h, "seq").parse().unwrap(),
        }))
    }

    fn checkpoint_at_or_before(&self, _stream: &str, seq: u64) -> Result<Option<AnchorBytes>, PkgError> {
        Ok(self.checkpoints.iter().rev().find(|c| c.seq <= seq).cloned())
    }

    fn session_header_at_or_before(&self, _stream: &str, seq: u64) -> Result<Option<u64>, PkgError> {
        let headers = self.entries.iter().zip(1u64..).filter(|(e, _)| text(&e.header, "kind") == "session_header");
        Ok(headers.map(|(_, s)| s).filter(|s| *s <= seq).last())
    }

    fn read_range(
        &self,
        _stream: &str,
        first: u64,
        last: u64,
        each: &mut dyn FnMut(SourceEntry) -> Result<(), PkgError>,
    ) -> Result<(), PkgError> {
        for (e, seq) in self.entries.iter().zip(1u64..).filter(|(_, s)| (first..=last).contains(s)) {
            self.read.borrow_mut().push(seq);
            each(e.clone())?;
        }
        Ok(())
    }
}

/// Writes the segment and walks it as `verify.check_chain` does.
fn assert_verifies(j: &Golden, seg: &JournalSegment) {
    let members = seg.clone().into_members().unwrap();
    assert_eq!(members[0].path.as_str(), "journal/segment.jsonl");
    let anchors: Vec<AnchorCheckpoint> = seg
        .checkpoints
        .iter()
        .zip(&members[1..])
        .map(|((seq, bytes), m)| {
            assert_eq!((m.path.as_str(), &m.body), (format!("journal/checkpoints/{seq}.json").as_str(), bytes));
            AnchorCheckpoint::from_checkpoint(&fid_chain::parse_checkpoint(&m.body).unwrap())
        })
        .collect();
    let walk = walk_segment_bytes(&members[0].body, &anchors).unwrap();
    assert_eq!(walk.verdict, ChainVerdict::Valid, "{:?}", walk.findings);
    assert_eq!(walk.entries_verified, seg.last_seq - seg.first_seq + 1);

    for (line, seq) in seg.entries.iter().zip(seg.first_seq..) {
        assert_eq!(&fid_canon::canonicalize(line).unwrap(), line, "entry {seq} is not canonical");
        let header = to_canonical_bytes(&obj(&parse(line).unwrap())["header"]).unwrap();
        assert_eq!(fid_trust_canon::entry_hash(&header).unwrap(), j.hash(seq as usize), "entry {seq}");
    }
}

fn rejected(j: &Golden, seqs: &[usize], why: &str) {
    let e = choose(j, &j.refs(seqs)).unwrap_err();
    assert_eq!(e.code(), "pkg.schema_invalid");
    assert!(e.to_string().contains(why), "{e}");
}

#[test]
fn the_golden_journal_is_one_the_journal_itself_accepts() {
    let j = small();
    for e in &j.entries {
        fid_journal::entry::EntryHeader::from_value(&e.header).unwrap().verify_hash().unwrap();
    }
    for c in &j.checkpoints {
        assert_eq!(fid_journal::checkpoint::Checkpoint::from_bytes(&c.bytes).unwrap().seq, c.seq);
    }
}

#[test]
fn ac1_starts_at_the_latest_checkpoint_before_the_first_entry() {
    let j = small();
    let seg = choose(&j, &j.refs(&[37, 23, 23])).unwrap();
    assert_eq!((seg.first_seq, seg.last_seq, seg.entries.len()), (10, 37, 28));
    assert_eq!((seg.stream.as_str(), seg.branch.as_str()), ("main", "main"));
    assert_eq!(seg.checkpoints, vec![(10, j.checkpoints[0].bytes.clone())]);
    // Only the chosen range was read, and the entry of the other branch at 30 is in it.
    assert_eq!(*j.read.borrow(), (10..=37).collect::<Vec<u64>>());
    assert_eq!(text(&obj(&parse(&seg.entries[20]).unwrap())["header"], "branch"), "trial");
    assert_verifies(&j, &seg);
    // Nothing is redacted, so the lines are the journal's own.
    let whole = std::fs::read(format!("{FIX}/journal/golden/small.jsonl")).unwrap();
    let source: Vec<&[u8]> = whole.split(|b| *b == b'\n').skip(9).take(28).collect();
    assert_eq!(seg.entries, source);
}

#[test]
fn a_checkpoint_on_the_first_entry_itself_anchors_it() {
    let j = small();
    let seg = choose(&j, &j.refs(&[40])).unwrap();
    assert_eq!((seg.first_seq, seg.last_seq), (40, 40));
    assert_verifies(&j, &seg);
}

#[test]
fn ac2_starts_at_the_session_header_without_a_checkpoint() {
    let mut j = small();
    let seg = choose(&j, &j.refs(&[3, 5])).unwrap();
    assert_eq!((seg.first_seq, seg.last_seq), (1, 5));
    assert!(seg.checkpoints.is_empty());
    assert_verifies(&j, &seg);

    // The header of the session that holds the entry, not of the first session.
    j.checkpoints.clear();
    let seg = choose(&j, &j.refs(&[23, 25])).unwrap();
    assert_eq!((seg.first_seq, seg.last_seq), (20, 25));
    assert_verifies(&j, &seg);
}

#[test]
fn ac3_a_redacted_field_loses_its_body_and_salt_and_keeps_its_commitment() {
    // The body and the salt of one field are gone. The journal says that it was redacted; without that mark the same
    // journal is a damaged one.
    let mut gone = load("pkg/content/redacted/journal.jsonl");
    rejected(&gone, &[23, 37], "entry 25: the body of reason is missing and not marked as redacted");
    gone.entries[24].redacted.insert("reason".into());
    // The same journal when the redaction is only a mark and the body is still stored.
    let mut marked = small();
    marked.entries[24].redacted.insert("reason".into());

    let seg = choose(&gone, &gone.refs(&[23, 37])).unwrap();
    assert_eq!(seg, choose(&marked, &marked.refs(&[23, 37])).unwrap());
    let line = parse(&seg.entries[15]).unwrap();
    let (header, payload) = (&obj(&line)["header"], obj(&obj(&line)["payload"]));
    assert_eq!(text(header, "seq"), "25");
    assert!(!payload.contains_key("reason") && !obj(&payload["salts"]).contains_key("reason"));
    assert!(payload.contains_key("args"));
    assert_eq!(text(header, "reason_commit"), text(&small().entries[24].header, "reason_commit"));
    let shipped = String::from_utf8(seg.entries.concat()).unwrap();
    assert!(!shipped.contains("\"step 25\"") && shipped.contains("\"step 24\""));
    assert_verifies(&small(), &seg);
}

#[test]
fn ac4_unknown_entries_and_split_branches_are_refused() {
    let j = small();
    let unknown = sha(b"nowhere");
    let mut refs = j.refs(&[23]);
    refs.push(EntryRef { record: "bore-7".into(), entry: unknown });
    let e = choose(&j, &refs).unwrap_err();
    assert_eq!(e, PkgError::EntryMissing { record: "bore-7".into(), entry: unknown });
    assert!(e.to_string().contains("bore-7") && e.to_string().contains(unknown.as_str()));

    let e = choose(&j, &j.refs(&[23, 30])).unwrap_err();
    assert_eq!((e.code(), e.to_string().as_str()), ("pkg.segment_split", "pkg.segment_split: main/main, main/trial"));
}

#[test]
fn a_segment_that_nothing_anchors_is_refused() {
    let mut j = small();
    rejected(&j, &[], "no included record");
    j.checkpoints.clear();
    j.entries[0].header = j.entries[1].header.clone();
    rejected(&j, &[3], "neither a checkpoint nor a session header");
}

#[test]
fn a_damaged_journal_is_never_exported() {
    let mut j = small();
    obj_mut(&mut j.entries[14].header).insert("branch".into(), CValue::Str("trial".into()));
    rejected(&j, &[12, 16], "entry 15: the header does not match its hash");

    // A rewritten entry with a fresh hash no longer links to its successor.
    let header = obj_mut(&mut j.entries[14].header);
    header.remove("hash");
    let hash = sha(&to_canonical_bytes(&CValue::Obj(header.clone())).unwrap());
    header.insert("hash".into(), CValue::Str(hash.to_string()));
    rejected(&j, &[12, 16], "entry 16: the entry does not link");

    let mut j = small();
    obj_mut(j.entries[14].payload.as_mut().unwrap()).insert("reason".into(), CValue::Str("other".into()));
    rejected(&j, &[12, 16], "entry 15: a payload field does not match its commitment");

    let mut j = small();
    obj_mut(j.entries[14].payload.as_mut().unwrap()).insert("note".into(), CValue::Str("secret".into()));
    rejected(&j, &[12, 16], "entry 15: a payload field has no commitment");

    // A body that is gone is damage unless it is marked as redacted, one field or all of them.
    let mut j = small();
    let payload = obj_mut(j.entries[14].payload.as_mut().unwrap());
    payload.remove("reason").unwrap();
    obj_mut(payload.get_mut("salts").unwrap()).remove("reason").unwrap();
    rejected(&j, &[12, 16], "entry 15: the body of reason is missing and not marked as redacted");
    j.entries[14].redacted.insert("reason".into());
    choose(&j, &j.refs(&[12, 16])).unwrap();
    j.entries[14].payload = None;
    rejected(&j, &[12, 16], "is missing and not marked as redacted");

    let mut j = small();
    let refs = j.refs(&[12, 16]);
    j.entries.remove(12);
    assert!(choose(&j, &refs).unwrap_err().to_string().contains("not consecutive"));

    let mut j = small();
    j.checkpoints[0].head = sha(b"other");
    rejected(&j, &[12], "checkpoint 10 does not match");
    let mut j = small();
    j.checkpoints[0].bytes.push(b' ');
    rejected(&j, &[12], "not in canonical form");
}
