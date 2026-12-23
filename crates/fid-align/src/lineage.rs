//! What went into a pose (ALN.MODEL.ADOPT REQ-003).
//!
//! A release has to know every alignment behind a result, also when a link to it is gone: the alignment was
//! deleted, it was changed, or the frame that locks were named in does not exist any more. So the project
//! keeps, for every content an alignment ever had, whether its fit was finished, and which contents went into it.
//! Contents are never removed. A named frame has contents as well.

use crate::{
    adopt::Blocker,
    element::{id_value, obj},
    runs::value_digest,
    workspace::{missing, text, Workspace, R},
    AlignmentStatus,
};
use fid_canon::CValue as V;
use fid_types::Digest;
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};

/// An alignment or a named frame with one of the contents it had.
pub(crate) type Version = (Uuid, Digest);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Content {
    /// `not_converged`, `ambiguous` or `failed`. A later `outdated` does not hide it.
    status: Option<AlignmentStatus>,
    behind: BTreeSet<Version>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Lineage {
    contents: BTreeMap<Version, Content>,
    /// What went into a frame or a result when it was made or moved.
    taken: BTreeMap<Uuid, BTreeSet<Version>>,
    /// The content that a named frame has now.
    frames: BTreeMap<Uuid, Version>,
}

impl Lineage {
    pub fn take(&mut self, key: Uuid, from: impl IntoIterator<Item = Version>) {
        self.taken.entry(key).or_default().extend(from);
    }

    /// `key` is no longer there.
    pub fn forget(&mut self, key: Uuid) {
        self.taken.remove(&key);
    }

    /// What `key` was made from has `contents`, and more came in since where that is not all of them.
    pub fn has_taken(&self, key: Uuid, contents: &BTreeSet<Version>) -> bool {
        self.taken.get(&key).is_some_and(|t| contents.is_subset(t))
    }

    /// What blocks the contents in `from`, by alignment. `now` tells whether an alignment has a content at present.
    fn blockers(
        &self,
        from: impl IntoIterator<Item = Version>,
        now: impl Fn(&Version) -> bool,
    ) -> BTreeMap<Uuid, Blocker> {
        let (mut next, mut seen) = (from.into_iter().collect::<Vec<_>>(), BTreeSet::new());
        let mut out = BTreeMap::new();
        while let Some(v) = next.pop() {
            let Some(c) = self.contents.get(&v).filter(|_| seen.insert(v)) else { continue };
            if let Some(status) = c.status {
                let b = out.entry(v.0).or_insert(Blocker { alignment: v.0, current: false, status });
                b.current |= now(&v);
            }
            next.extend(c.behind.iter().copied());
        }
        out
    }
}

impl Workspace {
    fn version(&self, key: Uuid) -> Option<Version> {
        self.model.get(&key).map(|a| (key, a.digest())).or_else(|| self.lineage.frames.get(&key).copied())
    }

    /// The content of the frame `key`: what the place it was given, and what has moved it since, are in.
    pub fn frame_digest(&self, key: Uuid) -> Option<Digest> {
        self.lineage.frames.get(&key).map(|v| v.1)
    }

    /// The frame `key` was made with the content `made`, from what `behind` says.
    pub(crate) fn frame_made(&mut self, key: Uuid, made: Digest, behind: BTreeSet<Version>) {
        self.lineage.contents.insert((key, made), Content { status: None, behind });
        self.lineage.frames.insert(key, (key, made));
    }

    /// A deletion moved the frame `key`, by which `more` went into its place.
    pub(crate) fn frame_moved(&mut self, key: Uuid, more: BTreeSet<Version>) -> R<()> {
        let before = *self.lineage.frames.get(&key).ok_or_else(missing)?;
        let one = |v: &Version| V::Arr(vec![id_value(&v.0), text(v.1.as_str())]);
        let now = value_digest(&obj([("from", one(&before)), ("with", V::Arr(more.iter().map(one).collect()))]))?;
        let behind = more.into_iter().filter(|v| *v != before).chain([before]).collect();
        self.lineage.contents.insert((key, now), Content { status: None, behind });
        self.lineage.frames.insert(key, (key, now));
        Ok(())
    }

    pub(crate) fn frame_gone(&mut self, key: Uuid) {
        self.lineage.frames.remove(&key);
    }

    /// What went into the result `key`. For a frame its content says that.
    fn results_took(&self, key: Uuid) -> impl Iterator<Item = &Version> {
        let frame = self.lineage.frames.contains_key(&key);
        self.lineage.taken.get(&key).filter(|_| !frame).into_iter().flatten()
    }

    /// The contents that make the place of `key` now, of all its parents too.
    pub(crate) fn contents_of(&self, key: Uuid) -> BTreeSet<Version> {
        let (mut next, mut seen, mut out) = (vec![key], BTreeSet::new(), BTreeSet::new());
        while let Some(k) = next.pop() {
            if !seen.insert(k) {
                continue;
            }
            out.extend(self.version(k));
            out.extend(self.results_took(k));
            if let Some(a) = self.model.get(&k) {
                next.extend(a.parent().map(|p| p.id));
            } else if self.frame(k).is_some() {
                next.extend(self.edges.inputs_of(&k).into_iter().flatten());
            }
        }
        out
    }

    /// The content that `key` has from its solver, also when that ran again. What went into it are its inputs,
    /// `lock`, the frame that its locks are named in, and the parent, unless the transform was stated.
    pub(crate) fn made(&mut self, key: Uuid, lock: Option<Uuid>) {
        self.remember(key);
        let Some((a, version)) = self.model.get(&key).zip(self.version(key)) else { return };
        let stated = self.runs.get(&key).is_some_and(|r| r.0 == crate::SET_MATRIX);
        let from = lock.into_iter().chain(a.parent().map(|p| p.id).filter(|_| !stated));
        let behind = from.chain(a.inputs().iter().map(|i| i.id)).flat_map(|k| self.contents_of(k)).collect();
        self.lineage.contents.insert(version, Content { status: bad(a.status()), behind });
    }

    /// `key` had the content `before` and was edited, by which `more` went into it.
    pub(crate) fn remade(&mut self, key: Uuid, before: Digest, more: Option<Version>) {
        let Some(version) = self.version(key) else { return };
        let mut content = self.lineage.contents.get(&(key, before)).cloned().unwrap_or_default();
        content.behind.extend(more);
        self.lineage.contents.insert(version, content);
    }

    /// Everything that blocks `key`: what went into it when it was made, and what it depends on now.
    pub(crate) fn blockers(&self, key: Uuid) -> BTreeMap<Uuid, Blocker> {
        let (mut next, mut seen, mut from) = (vec![key], BTreeSet::new(), BTreeSet::new());
        while let Some(k) = next.pop() {
            if seen.insert(k) {
                from.extend(self.version(k));
                from.extend(self.results_took(k));
                next.extend(self.edges.inputs_of(&k).into_iter().flatten());
            }
        }
        self.lineage.blockers(from, |v| self.version(v.0) == Some(*v))
    }
}

fn bad(status: AlignmentStatus) -> Option<AlignmentStatus> {
    Some(status)
        .filter(|s| matches!(s, AlignmentStatus::NotConverged | AlignmentStatus::Ambiguous | AlignmentStatus::Failed))
}
