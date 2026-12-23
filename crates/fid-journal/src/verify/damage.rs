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
    cancelled, check_blobs, check_header, check_row, echo, header_text, located, names_before, placed, BlobSource,
    Checked, Failure, FailureKind, Found, Obj, ReadError, StoredEntry, VerifyOptions,
};
use crate::entry::{parse_digest, FIRST_SEQ, GENESIS_PREV};
use fid_canon::{parse_with_limits, CValue, Digest, MAX_DEPTH};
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
    fn add(&mut self, seq: u64) {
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
    /// `false` if a bound or the storage ended the walk: there may be more.
    pub complete: bool,
}

impl Damage {
    pub(super) fn new() -> Damage {
        let (dependants, without_payload) = (Named::default(), Named::default());
        Damage { count: 0, first: Vec::new(), dependants, without_payload, complete: true }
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
            ("complete".to_string(), CValue::Bool(self.complete)),
            ("count".to_string(), CValue::Str(self.count.to_string())),
            ("dependants".to_string(), self.dependants.to_value()),
            ("first".to_string(), CValue::Arr(self.first.iter().map(Failure::to_value).collect())),
            ("without_payload".to_string(), self.without_payload.to_value()),
        ]))
    }
}

/// What is lost with the damaged entries so far.
#[derive(Default)]
struct Lost {
    everything: bool,
    /// The IDs of what was written, and the digests of what it was.
    names: BTreeSet<String>,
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

    /// Whether the entry with the header `o` and the payload `payload` depends on it. What it wrote is then
    /// lost as well.
    fn takes(&mut self, o: &Obj, hash: Digest, payload: Option<&Obj>) -> bool {
        let follows = matches!(o.get("logical_parent"), Some(CValue::Str(p))
            if parse_digest(p).is_some_and(|p| self.entries.contains(&p.0)));
        let on_lost_branch = follows || self.branches.contains(header_text(o, "branch"));
        let takes = self.everything
            || on_lost_branch
            || (!self.names.is_empty()
                && (o.get("command").is_some_and(|c| self.named_in(c))
                    || payload.is_some_and(|p| {
                        ["args", "events"].iter().any(|k| p.get(*k).is_some_and(|v| self.named_in(v)))
                    })));
        if takes {
            self.wrote(o);
        }
        if on_lost_branch && !self.everything {
            self.branches.insert(header_text(o, "branch").to_string());
            self.entries.insert(hash.0);
            self.grown();
        }
        takes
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
        words.filter(|w| w.len() == UUID_LEN || w.len() == HEX_LEN).any(|w| self.names.contains(w))
    }

    /// The results of the entry with the header `o` are lost.
    fn wrote(&mut self, o: &Obj) {
        if self.everything {
            return;
        }
        let Some(CValue::Obj(command)) = o.get("command") else { return };
        let Some(CValue::Arr(outputs)) = command.get("outputs") else { return };
        for output in outputs {
            let CValue::Obj(output) = output else { continue };
            for (member, prefix) in [("entity", ""), ("digest", "sha256:")] {
                if let Some(CValue::Str(name)) = output.get(member) {
                    self.names.insert(name.strip_prefix(prefix).unwrap_or(name).to_string());
                }
            }
        }
        self.grown();
    }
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
    walk(stream, opts, rows, blobs, &mut damage)?;
    Ok(damage)
}

/// Walks the entries of a whole journal and adds what does not verify to `damage`.
pub(super) fn walk<R, B>(
    stream: &str,
    opts: &VerifyOptions,
    rows: R,
    blobs: &mut B,
    damage: &mut Damage,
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
    let (mut lost, mut seen) = (Lost::default(), BTreeSet::new());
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
            (lost.everything, before) = (true, None);
        }
        position = col.checked_add(1).ok_or_else(|| ReadError::InputLimit("sequence overflow".into()))?;
        // An entry that claims to be of a newer version is damage itself if this one does not follow from it.
        let refuted = newer.take().filter(|(_, claims)| !names_before(&row, &claims.hash));
        if let Some((at, claims)) = &refuted {
            let f = super::found(FailureKind::Link, "broken", "the entry after it does not follow from it");
            damage.add(located(stream, Some(*at), f), 1);
            lost.header(claims);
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
            before = Some(claimed(&row));
            lost.header(&row);
            damage.add(located(stream, Some(col), broken.unwrap_or_else(unknown)), 1);
            continue;
        };
        let named = parse_digest(header_text(&o, "prev"));
        let linked = before.as_ref().is_none_or(|before| named.is_some_and(|n| before.contains(&n)));
        before = Some(broken.iter().flat_map(|_| claimed(&row)).chain([hash]).collect());
        let mut failure = broken;
        if failure.is_none() && !linked && refuted.is_none() {
            let detail = format!("prev {} is not the entry before it", echo(header_text(&o, "prev")));
            let reason = if col == FIRST_SEQ { "genesis" } else { "broken" };
            failure = Some(super::found(FailureKind::Link, reason, detail));
        }
        let mut checked = Checked::default();
        let mut payload = None;
        if failure.is_none() {
            match check_blobs(&row, col, &o, opts, blobs, &mut seen, &mut checked)? {
                Ok((content, _)) => payload = content,
                Err(f) => failure = Some(f),
            }
        }
        if checked.without_payload > 0 && failure.is_none() {
            damage.without_payload.add(col);
        }
        if failure.is_some() || checked.without_payload > 0 {
            lost.wrote(&o);
        } else if lost.takes(&o, hash, payload.as_ref()) {
            damage.dependants.add(col);
        }
        if let Some(f) = failure {
            damage.add(located(stream, Some(col), f), 1);
        }
    }
    Ok(())
}

/// Never used: a row without a sound header has a failure.
fn unknown() -> Found {
    super::found(FailureKind::Hash, "malformed", "header")
}
