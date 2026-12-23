//! Everything in a journal that does not verify, and what depends on it (D-134, part 2; REQ-013, REQ-014,
//! REQ-016).
//!
//! [`super::verify_rows`] stops at the first failure, which is enough to refuse a journal. This is a second
//! walk, for the person who has to know what is left. It uses the same checks of an entry and goes on:
//!
//! - After a damaged payload or blob the chain follows from the header.
//! - After a damaged header the next entry has to name the hash that the column or the header itself says. If
//!   it names neither, its link is damage too, and the walk goes on from there.
//! - After entries that are gone, any entry follows.
//!
//! *Dependants* are the later entries that name something which a damaged entry or a dependant wrote: its ID, or
//! the digest of what it was, anywhere in their arguments, events, inputs or outputs. An entry that used
//! something without naming it, as the active stage, is not found. If the header of an entry is lost, nobody
//! knows what it wrote: every later entry on its branch counts, and every entry that follows from one of these
//! on another branch. If an entry is gone, nobody knows its branch, and every later entry counts.

use super::{
    cancelled, check_blobs, check_header, check_row, echo, header_text, located, names_before, payload_matches, placed,
    BlobSource, Checked, Failure, FailureKind, Found, Obj, ReadError, StoredEntry, VerifyOptions, Walked,
};
use crate::entry::{parse_digest, FIRST_SEQ, GENESIS_PREV};
use fid_canon::{digest_bytes, parse_with_limits, CValue, Digest, MAX_DEPTH};
use std::collections::{BTreeMap, BTreeSet};

/// Most failures, dependants and entries without payload that are named; all are counted.
pub const MAX_NAMED: usize = 1_000;
/// Most IDs and digests, branches and entries remembered as lost. With more, every later entry counts as a dependant.
const MAX_LOST: usize = 1_000_000;

/// Sequence numbers: the first [`MAX_NAMED`] of them, and how many there are.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Named {
    pub count: u64,
    pub first: Vec<u64>,
}

impl Named {
    pub(super) fn add(&mut self, seq: u64) {
        self.count = self.count.saturating_add(1);
        if self.first.len() < MAX_NAMED {
            self.first.push(seq);
        }
    }

    fn to_value(&self) -> CValue {
        let first = self.first.iter().map(|n| CValue::Str(n.to_string())).collect();
        CValue::Obj(BTreeMap::from([
            ("count".to_string(), CValue::Str(self.count.to_string())),
            ("first".to_string(), CValue::Arr(first)),
        ]))
    }
}

/// What does not verify in a journal, and what depends on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Damage {
    /// How many failures there are. Entries that are gone count one each.
    pub count: u64,
    /// The first [`MAX_NAMED`]: those of entries in their order, then those of checkpoints and other rows.
    pub first: Vec<Failure>,
    pub dependants: Named,
    /// Sound entries whose payload is not there. That is no failure (REQ-007), and still nobody can read them.
    pub without_payload: Named,
    /// Entries that accept a loss ([`super::loss`]).
    pub accepted: Named,
    /// `false` if a bound or the storage ended the walk: there may be more.
    pub complete: bool,
}

impl Damage {
    pub(super) fn new() -> Damage {
        let (dependants, without_payload, accepted) = (Named::default(), Named::default(), Named::default());
        Damage { count: 0, first: Vec::new(), dependants, without_payload, accepted, complete: true }
    }

    pub(super) fn add(&mut self, failure: Failure, entries: u64) {
        self.count = self.count.saturating_add(entries);
        if self.first.len() < MAX_NAMED {
            self.first.push(failure);
        }
    }

    /// The member `damage` of the result.
    pub fn to_value(&self) -> CValue {
        CValue::Obj(BTreeMap::from([
            ("accepted".to_string(), self.accepted.to_value()),
            ("complete".to_string(), CValue::Bool(self.complete)),
            ("count".to_string(), CValue::Str(self.count.to_string())),
            ("dependants".to_string(), self.dependants.to_value()),
            ("first".to_string(), CValue::Arr(self.first.iter().map(Failure::to_value).collect())),
            ("without_payload".to_string(), self.without_payload.to_value()),
        ]))
    }
}

/// What an entry with a sound header is worth to somebody who reads the state of the project ([`Reading`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// It can be read, and it names nothing that is lost.
    Sound,
    /// Its content is damaged or gone, or it names something that is lost.
    Lost,
    /// It follows from an entry whose header is lost, so nobody knows what came before it.
    Adrift,
}

/// What the walk tells somebody who reads the state of a damaged project. A file that an entry only refers to
/// is no part of the state: what was recorded from it stands.
pub struct Reading<'a> {
    /// Entries that nobody can apply although they can be read, by sequence. What they wrote is lost.
    pub unusable: &'a BTreeSet<u64>,
    /// Gets each entry with a sound header, in order.
    pub each: &'a mut dyn FnMut(Walked<'_>, Standing),
    /// The IDs and digests of what is lost, each with the entry that wrote it.
    pub lost: BTreeMap<String, u64>,
    /// Entries of which not even the header is left.
    pub unknown: u64,
    /// One of these was the entry that made the project, as a remainder of its header says.
    pub made: bool,
    /// Of one of these nothing says which command it was.
    pub traceless: bool,
}

impl<'a> Reading<'a> {
    pub fn new(unusable: &'a BTreeSet<u64>, each: &'a mut dyn FnMut(Walked<'_>, Standing)) -> Reading<'a> {
        Reading { unusable, each, lost: BTreeMap::new(), unknown: 0, made: false, traceless: false }
    }

    /// Takes note of an entry whose header does not verify.
    fn headless(&mut self, row: &StoredEntry) {
        self.unknown = self.unknown.saturating_add(1);
        let says = |what: &str| row.header.windows(what.len()).any(|w| w == what.as_bytes());
        self.made |= says("project.save_project_as") || says("project.create_project");
        self.traceless |= !["\"session_header\"", "\"head_move\"", "\"id\":\""].iter().any(|k| says(k));
    }
}

/// What is lost with the damaged entries so far.
#[derive(Default)]
struct Lost {
    everything: bool,
    /// The IDs of what was written, and the digests of what it was, with the entry that wrote it.
    names: BTreeMap<String, u64>,
    branches: BTreeSet<String>,
    /// The entries on those branches, which one on another branch may follow.
    entries: BTreeSet<[u8; 32]>,
}

impl Lost {
    fn grown(&mut self) {
        self.everything |= self.names.len().max(self.branches.len()).max(self.entries.len()) > MAX_LOST;
    }

    /// Nobody knows what `row` wrote.
    fn header(&mut self, row: &StoredEntry) {
        self.branches.insert(row.branch.clone());
        self.entries.extend(claimed(row).iter().map(|d| d.0));
        self.grown();
    }

    /// Whether the entry with the header `o` follows from one whose header is lost.
    fn follows(&self, o: &Obj) -> bool {
        let parent = matches!(o.get("logical_parent"), Some(CValue::Str(p))
            if parse_digest(p).is_some_and(|p| self.entries.contains(&p.0)));
        parent || self.branches.contains(header_text(o, "branch"))
    }

    /// Whether nobody knows what came before the entry with the header `o`.
    fn adrift(&self, o: &Obj) -> bool {
        self.everything || self.follows(o)
    }

    /// Whether the entry with the header `o` and the payload `payload` depends on it. What it wrote is then
    /// lost as well.
    fn takes(&mut self, o: &Obj, hash: Digest, seq: u64, payload: Option<&Obj>) -> bool {
        let on_lost_branch = self.follows(o);
        let takes = self.everything
            || on_lost_branch
            || (!self.names.is_empty()
                && (self.named_by(o)
                    || payload.is_some_and(|p| {
                        ["args", "events"].iter().any(|k| p.get(*k).is_some_and(|v| self.named_in(v)))
                    })));
        if takes {
            self.wrote(o, seq);
        }
        if on_lost_branch && !self.everything {
            self.branches.insert(header_text(o, "branch").to_string());
            self.entries.insert(hash.0);
            self.grown();
        }
        takes
    }

    /// Whether the header `o` names something that is lost: as an input, or as what it wrote again.
    fn named_by(&self, o: &Obj) -> bool {
        let Some(CValue::Obj(command)) = o.get("command") else { return false };
        let outputs = match command.get("outputs") {
            Some(CValue::Arr(outputs)) => outputs.as_slice(),
            _ => &[],
        };
        // Two outputs can have the same digest by chance, as all that were deleted.
        let entity =
            |output: &CValue| matches!(output, CValue::Obj(o) if o.get("entity").is_some_and(|e| self.named_in(e)));
        command.get("inputs").is_some_and(|inputs| self.named_in(inputs)) || outputs.iter().any(entity)
    }

    /// Whether `v` names something that is lost, in a text or as a key. The parser bounds its depth.
    fn named_in(&self, v: &CValue) -> bool {
        match v {
            CValue::Str(s) => self.named(s),
            CValue::Arr(items) => items.iter().any(|v| self.named_in(v)),
            CValue::Obj(members) => members.iter().any(|(k, v)| self.named(k) || self.named_in(v)),
            _ => false,
        }
    }

    /// Whether the text `s` holds an ID or a digest that is lost, also as a part, as in a path of IDs.
    fn named(&self, s: &str) -> bool {
        let words = s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'));
        words.filter(|w| w.len() == UUID_LEN || w.len() == HEX_LEN).any(|w| self.names.contains_key(w))
    }

    /// The results of the entry with the header `o` are lost.
    fn wrote(&mut self, o: &Obj, seq: u64) {
        if self.names.len() > MAX_LOST {
            return;
        }
        let Some(CValue::Obj(command)) = o.get("command") else { return };
        let Some(CValue::Arr(outputs)) = command.get("outputs") else { return };
        for output in outputs {
            let CValue::Obj(output) = output else { continue };
            for (member, prefix) in [("entity", ""), ("digest", "sha256:")] {
                if let Some(CValue::Str(name)) = output.get(member).filter(|v| !is_tombstone(v)) {
                    self.names.entry(name.strip_prefix(prefix).unwrap_or(name).to_string()).or_insert(seq);
                }
            }
        }
        self.grown();
    }
}

/// Whether an output says that its element was deleted. That names nothing.
fn is_tombstone(digest: &CValue) -> bool {
    matches!(digest, CValue::Str(d) if parse_digest(d) == Some(crate::entry::TOMBSTONE))
}

/// The length of an ID in a text, and of a digest without `sha256:`.
const UUID_LEN: usize = 36;
const HEX_LEN: usize = 64;

/// The digests that a damaged row and its header say the entry has, for the link of the next one.
fn claimed(row: &StoredEntry) -> Vec<Digest> {
    let header = parse_with_limits(&row.header, super::MAX_HEADER_BYTES, MAX_DEPTH);
    let own = match &header {
        Ok(CValue::Obj(o)) => parse_digest(header_text(o, "hash")),
        _ => None,
    };
    let column = parse_digest(&row.hash);
    column.into_iter().chain(own.filter(|own| Some(*own) != column)).collect()
}

/// What does not verify in `rows`, the entries of a whole journal of `stream`, and what depends on it. The
/// checkpoints and the other tables are not looked at (`verify_whole_store` does).
pub fn damage_of_rows<R, B>(stream: &str, opts: &VerifyOptions, rows: R, blobs: &mut B) -> Result<Damage, ReadError>
where
    R: IntoIterator<Item = Result<StoredEntry, ReadError>>,
    B: BlobSource + ?Sized,
{
    let mut damage = Damage::new();
    walk(stream, opts, rows, blobs, &mut damage, None)?;
    Ok(damage)
}

/// Walks the entries of a whole journal and adds what does not verify to `damage`.
pub(super) fn walk<R, B>(
    stream: &str,
    opts: &VerifyOptions,
    rows: R,
    blobs: &mut B,
    damage: &mut Damage,
    mut reading: Option<&mut Reading<'_>>,
) -> Result<(), ReadError>
where
    R: IntoIterator<Item = Result<StoredEntry, ReadError>>,
    B: BlobSource + ?Sized,
{
    let mut position = FIRST_SEQ;
    // The hashes that the next entry may name as the one before it; `None` if that is not known.
    let mut before = Some(vec![GENESIS_PREV]);
    // The entry before, if a newer version of the program wrote it.
    let mut newer: Option<(u64, StoredEntry)> = None;
    // Whether the entry before has lost its header, and the branches that sound entries are on.
    let (mut headless, mut branches) = (false, BTreeSet::new());
    // What depends on any damage, and what the state lacks.
    let (mut lost, mut gone, mut seen) = (Lost::default(), Lost::default(), BTreeSet::new());
    let mut walked: u64 = 0;
    for row in rows {
        if cancelled(opts) {
            return Err(ReadError::Cancelled);
        }
        let row = row?;
        walked = walked.saturating_add(1);
        if walked > opts.max_entries {
            return Err(ReadError::InputLimit(format!("more than {} entries", opts.max_entries)));
        }
        let Some(col) = u64::try_from(row.seq).ok().filter(|col| *col >= position) else {
            let detail = format!("stored sequence {}", row.seq);
            damage.add(located(stream, Some(position), super::found(FailureKind::Sequence, "reorder", detail)), 1);
            continue;
        };
        if col > position {
            let detail = format!("the entries {position} to {} are gone", col - 1);
            damage.add(
                located(stream, Some(position), super::found(FailureKind::Sequence, "gap", detail)),
                col - position,
            );
            (lost.everything, gone.everything, before) = (true, true, None);
            if let Some(reading) = &mut reading {
                reading.unknown = reading.unknown.saturating_add(col - position);
                reading.traceless = true;
            }
        }
        position = col.checked_add(1).ok_or_else(|| ReadError::InputLimit("sequence overflow".into()))?;
        // An entry that claims to be of a newer version is damage itself if this one does not follow from it.
        let refuted = newer.take().filter(|(_, claims)| !names_before(&row, &claims.hash));
        if let Some((at, claims)) = &refuted {
            let f = super::found(FailureKind::Link, "broken", "the entry after it does not follow from it");
            damage.add(located(stream, Some(*at), f), 1);
            lost.header(claims);
            gone.header(claims);
        }
        let (sound, broken) = match check_row(&row, col, stream) {
            Ok(sound) => (Some(sound), None),
            Err(f) => {
                let f = match &before {
                    // It has to fit one of the hashes that the entry before it may have.
                    Some(before) if f.newer() => {
                        let mut all = before.iter().map(|prev| placed(f.clone(), &row, prev));
                        all.find(Found::newer)
                            .or_else(|| before.first().map(|prev| placed(f.clone(), &row, prev)))
                            .unwrap_or(f)
                    }
                    _ => f,
                };
                if f.newer() {
                    // No damage. Whether the next one follows is still to be seen.
                    before = Some(claimed(&row));
                    newer = Some((col, row));
                    continue;
                }
                // The header may be sound, and only the columns say something else.
                (check_header(&row.header, row.header_len).ok(), Some(f))
            }
        };
        let Some((o, hash)) = sound else {
            headless = true;
            if !branches.contains(&row.branch) {
                (lost.everything, gone.everything) = (true, true);
            }
            before = Some(claimed(&row));
            lost.header(&row);
            gone.header(&row);
            if let Some(reading) = &mut reading {
                reading.headless(&row);
            }
            damage.add(located(stream, Some(col), broken.unwrap_or_else(unknown)), 1);
            continue;
        };
        let named = parse_digest(header_text(&o, "prev"));
        let linked = before.as_ref().is_none_or(|before| named.is_some_and(|n| before.contains(&n)));
        if std::mem::take(&mut headless) && !linked {
            // Nothing of the entry before is sure, also not the branch in its column.
            (lost.everything, gone.everything) = (true, true);
        }
        branches.insert(header_text(&o, "branch").to_string());
        before = Some(broken.iter().flat_map(|_| claimed(&row)).chain([hash]).collect());
        let mut failure = broken;
        if failure.is_none() && !linked && refuted.is_none() {
            let detail = format!("prev {} is not the entry before it", echo(header_text(&o, "prev")));
            let reason = if col == FIRST_SEQ { "genesis" } else { "broken" };
            failure = Some(super::found(FailureKind::Link, reason, detail));
        }
        // An entry in the wrong place is not read, whatever it says.
        let placed_wrong = failure.is_some();
        let (mut checked, mut content, mut refs) = (Checked::default(), None, BTreeSet::new());
        if row.refs.len() > super::MAX_ENTRY_REFS {
            // No append writes so many.
            failure = Some(super::found(FailureKind::Blob, "bad_ref", "more blob rows than an entry can have"));
        } else if !placed_wrong {
            match check_blobs(&row, col, &o, opts, blobs, &mut seen, &mut checked)? {
                Ok((payload, named)) => (content, refs) = (payload, named),
                Err(f) => {
                    content = own_payload(&row, &o, blobs)?;
                    failure = Some(f);
                }
            }
        }
        if checked.without_payload > 0 && failure.is_none() {
            damage.without_payload.add(col);
        }
        if failure.is_some() || checked.without_payload > 0 {
            lost.wrote(&o, col);
        } else if lost.takes(&o, hash, col, content.as_ref()) {
            damage.dependants.add(col);
        }
        if let Some(reading) = &mut reading {
            let adrift = gone.adrift(&o);
            let takes = gone.takes(&o, hash, col, content.as_ref());
            let standing = match (adrift, takes || content.is_none() || reading.unusable.contains(&col)) {
                (true, _) => Standing::Adrift,
                (_, true) => Standing::Lost,
                _ => Standing::Sound,
            };
            if standing == Standing::Lost && !takes {
                gone.wrote(&o, col);
            }
            let (branch, kind) = (header_text(&o, "branch"), header_text(&o, "kind"));
            let entry = Walked { header: &o, seq: col, branch, kind, payload: content.as_ref(), refs: &refs };
            (reading.each)(entry, standing);
        }
        if let Some(f) = failure {
            damage.add(located(stream, Some(col), f), 1);
        }
    }
    if let Some(reading) = reading {
        reading.lost = gone.names;
    }
    Ok(())
}

/// The payload of the entry in `row` with the header `o`, if it is whole.
fn own_payload<B: BlobSource + ?Sized>(row: &StoredEntry, o: &Obj, blobs: &mut B) -> Result<Option<Obj>, ReadError> {
    let mut of_role = row.refs.iter().filter(|(role, _)| role == super::ROLE_PAYLOAD);
    let (Some((_, digest)), None) = (of_role.next(), of_role.next()) else { return Ok(None) };
    let Some(digest) = parse_digest(digest) else { return Ok(None) };
    let Some(bytes) = blobs.payload(&digest)? else { return Ok(None) };
    if bytes.len() > super::MAX_PAYLOAD_BYTES || digest_bytes(&bytes) != digest {
        return Ok(None);
    }
    Ok(payload_matches(o, &bytes).ok().map(|(content, _)| content))
}

/// Never used: a row without a sound header has a failure.
fn unknown() -> Found {
    super::found(FailureKind::Hash, "malformed", "header")
}
