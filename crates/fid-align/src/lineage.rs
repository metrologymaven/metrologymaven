//! What went into a pose (ALN.MODEL.ADOPT REQ-003).
//!
//! A release has to know every alignment behind a result, also when a link to it is gone: the alignment was
//! deleted, it was changed, or the frame that locks were named in does not exist any more. So the project
//! keeps, for every content an alignment ever had, whether a person stands behind it, whether its fit was
//! finished, and which contents went into it. Contents are never removed. A named frame has contents as well.

use crate::{
    adopt::Blocker,
    element::{id_value, obj},
    library::AlignmentDefinition,
    rps_run::Actor,
    runs::value_digest,
    workspace::{missing, text, Workspace, R},
    AlignmentStatus, PrincipalKind, ProvenanceState,
};
use fid_canon::CValue as V;
use fid_types::Digest;
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};

/// An alignment or a named frame with one of the contents it had.
pub(crate) type Version = (Uuid, Digest);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Content {
    /// A person made it or adopted it.
    accepted: bool,
    /// A person adopted it, and with it what went into it. A bad status stays one.
    adopted: bool,
    /// `not_converged`, `ambiguous` or `failed`. A later `outdated` does not hide it.
    status: Option<AlignmentStatus>,
    behind: BTreeSet<Version>,
    /// Where the parameters came from: a saved definition, and for that the alignment it was saved from. Only
    /// who stands behind those counts here. How that alignment turned out, and what it stood on, says nothing
    /// about a run on other data.
    numbers: BTreeSet<Version>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Lineage {
    contents: BTreeMap<Version, Content>,
    /// What went into a frame or a result when it was made or moved.
    taken: BTreeMap<Uuid, BTreeSet<Version>>,
    /// The content that a named frame has now.
    frames: BTreeMap<Uuid, Version>,
    /// Every frame whose maker is known, also those that are gone.
    made: BTreeSet<Uuid>,
    /// The definitions that an alignment was recalled from: its own, and the one that named its parent.
    recalled: BTreeMap<Uuid, BTreeSet<Version>>,
    /// Which save stands behind the name of a definition now.
    defined: BTreeMap<String, Version>,
    /// The alignments that a person made, changed or adopted at some time, also as a proposal.
    persons: BTreeSet<Uuid>,
    /// The names for which an agent has taken away an alignment that stood for them, and that choice.
    narrowed: BTreeMap<String, Version>,
}

impl Lineage {
    pub fn take(&mut self, key: Uuid, from: impl IntoIterator<Item = Version>) {
        self.taken.entry(key).or_default().extend(from);
    }

    /// What `key` was made from has `contents`, and more came in since where that is not all of them.
    pub fn has_taken(&self, key: Uuid, contents: &BTreeSet<Version>) -> bool {
        self.taken.get(&key).is_some_and(|t| contents.is_subset(t))
    }

    /// Records a content. One that a person accepted stays so when the alignment comes back to it: what was
    /// made from it is not in doubt. Whether the alignment itself is a proposal, its element says.
    fn put(&mut self, v: Version, mut c: Content) {
        if let Some(old) = self.contents.get(&v) {
            c.accepted |= old.accepted;
            c.adopted |= old.adopted;
        }
        self.contents.insert(v, c);
    }

    /// What blocks the contents in `from`, by alignment. A content nobody recorded blocks. `now` tells whether
    /// an alignment has a content at present.
    fn blockers(
        &self,
        from: impl IntoIterator<Item = Version>,
        now: impl Fn(&Version) -> bool,
        out: &mut BTreeMap<Uuid, Blocker>,
    ) {
        self.walk(from.into_iter().map(|v| (v, false, false)).collect(), now, out)
    }

    /// The same for contents with two flags: a person has adopted what they went into, and only their
    /// parameters went into it.
    fn walk(
        &self,
        mut next: Vec<(Version, bool, bool)>,
        now: impl Fn(&Version) -> bool,
        out: &mut BTreeMap<Uuid, Blocker>,
    ) {
        let mut seen = BTreeSet::new();
        while let Some((v, covered, numbers)) = next.pop() {
            if !seen.insert((v, covered, numbers)) {
                continue;
            }
            let none = Content::default();
            let c = self.contents.get(&v).unwrap_or(&none);
            let proposed = !covered && !c.accepted;
            let status = c.status.filter(|_| !numbers);
            if proposed || status.is_some() {
                let none = Blocker { alignment: v.0, proposed: false, current: false, status: None };
                let b = out.entry(v.0).or_insert(none);
                b.current |= now(&v);
                b.proposed |= proposed;
                b.status = b.status.or(status);
            }
            let covered = covered || c.adopted;
            next.extend(c.behind.iter().filter(|_| !numbers).map(|b| (*b, covered, false)));
            next.extend(c.numbers.iter().map(|b| (*b, covered, true)));
        }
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

    /// The frame `key` was made with the content `made` by `actor`, from what `behind` says.
    pub(crate) fn frame_made(&mut self, key: Uuid, made: Digest, actor: Option<&Actor<'_>>, behind: BTreeSet<Version>) {
        let accepted = actor.is_some_and(|a| a.kind == PrincipalKind::Human);
        self.lineage.put((key, made), Content { accepted, behind, ..Content::default() });
        self.lineage.frames.insert(key, (key, made));
        if actor.is_some() {
            self.lineage.made.insert(key);
        }
    }

    /// A deletion moved the frame `key`, by which `more` went into its place. What was adopted before stays so.
    pub(crate) fn frame_moved(&mut self, key: Uuid, more: BTreeSet<Version>) -> R<()> {
        let before = *self.lineage.frames.get(&key).ok_or_else(missing)?;
        let one = |v: &Version| V::Arr(vec![id_value(&v.0), text(v.1.as_str())]);
        let now = value_digest(&obj([("from", one(&before)), ("with", V::Arr(more.iter().map(one).collect()))]))?;
        let accepted = self.lineage.contents.get(&before).is_some_and(|c| c.accepted);
        let behind = more.into_iter().filter(|v| *v != before).chain([before]).collect();
        self.lineage.put((key, now), Content { accepted, behind, ..Content::default() });
        self.lineage.frames.insert(key, (key, now));
        Ok(())
    }

    pub(crate) fn frame_gone(&mut self, key: Uuid) {
        self.lineage.frames.remove(&key);
    }

    /// Whether a person made or adopted the content that the frame `key` has.
    pub(crate) fn frame_accepted(&self, key: Uuid) -> bool {
        let content = self.version(key).and_then(|v| self.lineage.contents.get(&v));
        content.is_some_and(|c| c.accepted)
    }

    /// Whether a frame that nobody stands behind went into the content of `key`, also one that is gone.
    pub(crate) fn took_unadopted_frame(&self, key: Uuid) -> bool {
        let mut found = BTreeMap::new();
        self.lineage.blockers(self.version(key), |_| true, &mut found);
        found.iter().any(|(k, b)| b.proposed && self.lineage.made.contains(k))
    }

    /// What went into the result `key`. For a frame its content says that, and who has adopted it.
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
        if a.provenance().kind() == PrincipalKind::Human {
            self.lineage.persons.insert(key);
        }
        let content = Content {
            accepted: a.provenance().state() == ProvenanceState::Human,
            adopted: false,
            status: bad(a.status()),
            behind: BTreeSet::new(),
            numbers: self.lineage.recalled.get(&key).cloned().unwrap_or_default(),
        };
        let from = lock.into_iter().chain(a.parent().map(|p| p.id).filter(|_| !stated));
        let behind = from.chain(a.inputs().iter().map(|i| i.id)).flat_map(|k| self.contents_of(k)).collect();
        self.lineage.put(version, Content { behind, ..content });
    }

    /// `key` had the content `before` and was edited, by which `more` went into it.
    pub(crate) fn remade(&mut self, key: Uuid, before: Digest, more: Option<Version>) {
        let Some((a, version)) = self.model.get(&key).zip(self.version(key)) else { return };
        let old = self.lineage.contents.get(&(key, before)).cloned().unwrap_or_default();
        let mut behind = old.behind.clone();
        behind.extend(more);
        let accepted = a.provenance().state() != ProvenanceState::Proposed;
        let adopted = a.provenance().state() == ProvenanceState::Adopted;
        self.lineage.put(version, Content { accepted, adopted, behind, ..old });
    }

    /// A definition was saved by `actor`. Every saver has a version of it: when an agent puts back what a person
    /// has replaced, that is the choice of the agent.
    pub(crate) fn saved_by(&mut self, made: &AlignmentDefinition, actor: Option<&Actor<'_>>) -> R<()> {
        let accepted = actor.is_some_and(|a| a.kind == PrincipalKind::Human);
        let numbers = BTreeSet::from([(made.source, made.source_digest)]);
        let by = actor.map_or(V::Null, |a| V::Obj(a.members().into_iter().collect()));
        let saved = value_digest(&obj([("definition", text(made.digest.as_str())), ("saved_by", by)]))?;
        self.lineage.put((made.source, saved), Content { accepted, numbers, ..Content::default() });
        self.lineage.defined.insert(made.name.clone(), (made.source, saved));
        // Who gives a name again has chosen what stands for it.
        self.lineage.narrowed.remove(&made.name);
        Ok(())
    }

    /// A person had a part in the alignment `key`.
    pub(crate) fn touched_by_a_person(&mut self, key: Uuid) {
        self.lineage.persons.insert(key);
    }

    /// Whether a person had a part in the alignment `key` at some time.
    pub(crate) fn is_a_persons(&self, key: Uuid) -> bool {
        self.lineage.persons.contains(&key)
    }

    /// The names had the alignments `before` standing for them until `actor` did something. A recall takes the one
    /// that stands for the name of its parent, so an agent that takes one of several away has chosen the parent. One
    /// that only agents had a part in is no choice of a person, and may go: `before` is without these.
    pub(crate) fn narrowed_by(
        &mut self,
        before: &BTreeMap<String, BTreeSet<Uuid>>,
        actor: Option<&Actor<'_>>,
    ) -> R<()> {
        let Some(actor) = actor.filter(|a| a.kind != PrincipalKind::Human) else { return Ok(()) };
        let now = if before.is_empty() { BTreeMap::new() } else { self.standing() };
        for (name, stood) in before {
            // Where none is left the next one has a maker of its own.
            let fewer = now.get(name).is_some_and(|n| !stood.is_subset(n));
            let Some(was) = self.lineage.defined.get(name).copied().filter(|_| fewer) else { continue };
            let by = V::Obj(actor.members().into_iter().collect());
            let choice = value_digest(&obj([("saved", text(was.1.as_str())), ("narrowed_by", by)]))?;
            let numbers = BTreeSet::from([was]);
            self.lineage.put((was.0, choice), Content { numbers, ..Content::default() });
            self.lineage.narrowed.insert(name.clone(), (was.0, choice));
        }
        Ok(())
    }

    /// The save behind the definition `name`.
    pub(crate) fn saved(&self, name: &str) -> R<Version> {
        self.lineage.defined.get(name).copied().ok_or_else(missing)
    }

    /// Who chose what stands for the name `name` of a parent.
    pub(crate) fn parent_named(&self, name: &str) -> R<Version> {
        self.lineage.narrowed.get(name).copied().map_or_else(|| self.saved(name), Ok)
    }

    /// `key` was recalled from the definitions `from`. Whether nobody stands behind one of them.
    pub(crate) fn numbers_from(&mut self, key: Uuid, from: BTreeSet<Version>) -> bool {
        let mut found = BTreeMap::new();
        self.lineage.walk(from.iter().map(|v| (*v, false, true)).collect(), |_| true, &mut found);
        if let Some(c) = self.version(key).and_then(|v| self.lineage.contents.get_mut(&v)) {
            c.numbers = from.clone();
            c.accepted &= found.is_empty();
        }
        self.lineage.recalled.insert(key, from);
        !found.is_empty()
    }

    /// A person adopted the content that `key` has.
    pub(crate) fn accept(&mut self, key: Uuid) {
        if let Some(c) = self.version(key).and_then(|v| self.lineage.contents.get_mut(&v)) {
            (c.accepted, c.adopted) = (true, true);
        }
    }

    /// Whether something nobody adopted went into the content of `key` or is that content.
    pub(crate) fn gives_unadopted(&self, key: Uuid) -> bool {
        let mut found = BTreeMap::new();
        self.lineage.blockers(self.version(key), |_| true, &mut found);
        found.values().any(|b| b.proposed)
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
        let mut out = BTreeMap::new();
        self.lineage.blockers(from, |v| self.version(v.0) == Some(*v), &mut out);
        // An agent that leaves a content as it was still proposes it (REQ-007).
        for a in seen.iter().filter_map(|k| self.model.get(k)) {
            if a.provenance().state() == ProvenanceState::Proposed {
                let none = Blocker { alignment: a.id(), proposed: true, current: true, status: None };
                let b = out.entry(a.id()).or_insert(none);
                (b.proposed, b.current) = (true, true);
            }
        }
        out
    }
}

fn bad(status: AlignmentStatus) -> Option<AlignmentStatus> {
    Some(status)
        .filter(|s| matches!(s, AlignmentStatus::NotConverged | AlignmentStatus::Ambiguous | AlignmentStatus::Failed))
}
