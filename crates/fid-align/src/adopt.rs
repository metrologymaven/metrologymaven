//! Who made an alignment, who changed it and who accepted it (spec node `ALN.MODEL.ADOPT`, D-072).
//!
//! The record names the true actor, a person, an agent or a script, and never blocks: what an agent makes counts
//! like what a person makes, and nobody has to accept it. Whoever wants to can, with `align.adopt_alignment@1` and
//! the content digest that they looked at. An acceptance is for that content; after a change it is not shown.
//!
//! [`Workspace::release_block`] tells what stands in the way of a release for everybody alike: a fit that did not
//! settle, failed, or has several solutions of which none was chosen.

use crate::{
    element::{id_value, obj},
    rps_run::Actor,
    workspace::{field, id, invalid, missing, string, text, EditError, Fields, Workspace, R},
    Alignment, AlignmentStatus, PrincipalKind,
};
use fid_canon::CValue as V;
use fid_types::Digest;
use fid_uuid::Uuid;

/// Registry command ID and journal name of the adoption.
pub const ADOPT_ALIGNMENT: &str = "align.adopt_alignment@1";
/// Longest note of an adoption, in bytes.
pub const MAX_NOTE_BYTES: usize = 1024;

/// An acceptance of an alignment (REQ-004).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adoption {
    pub by: String,
    pub kind: PrincipalKind,
    /// UTC, RFC 3339.
    pub at: String,
    /// The content that was adopted.
    pub digest: Digest,
}

/// Who did something with an alignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub by: String,
    pub kind: PrincipalKind,
}

/// What the project knows about the provenance of an alignment besides the element itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Custody {
    /// The session of the agent that made it (REQ-001). A person and a script have none.
    pub session: Option<u64>,
    /// The last change of it, when its event names who made that.
    pub changed: Option<Change>,
    pub adopted: Option<Adoption>,
    /// An adoption that is in the journal but not given, because the alignment has another content there.
    pub lapsed: Option<Adoption>,
}

/// An alignment or a named frame that stands in the way of a release (REQ-003). It can be one that is deleted, or a content
/// that the alignment no longer has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocker {
    pub alignment: Uuid,
    /// The block is about the content that the alignment has now. Otherwise it is about an earlier one, and what was
    /// made from that has to be made again.
    pub current: bool,
    /// `not_converged`, `ambiguous` or `failed`.
    pub status: AlignmentStatus,
}

impl Actor<'_> {
    /// As an event records the caller. Without a session the member is left out.
    pub(crate) fn members(&self) -> Vec<(String, V)> {
        let mut out =
            vec![("kind".to_string(), text(self.kind.as_str())), ("principal".to_string(), text(self.principal))];
        out.extend(self.session.map(|n| ("session".to_string(), text(&n.to_string()))));
        out
    }
}

/// The caller that [`Actor::members`] recorded in `o`.
pub(crate) fn recorded(o: &Fields) -> R<Actor<'_>> {
    let session = o.get("session").map(|v| string(v)?.parse::<u64>().map_err(|_| invalid())).transpose()?;
    let kind = PrincipalKind::parse(string(field(o, "kind")?)?).map_err(|_| invalid())?;
    Ok(Actor { principal: string(field(o, "principal")?)?, kind, session })
}

/// The caller that the event `o` names, if it names one.
pub(crate) fn actor_of(o: &Fields) -> R<Option<Actor<'_>>> {
    match o.get("actor") {
        Some(V::Obj(a)) => recorded(a).map(Some),
        Some(_) => Err(invalid()),
        None => Ok(None),
    }
}

impl Workspace {
    pub fn custody(&self, key: Uuid) -> Option<&Custody> {
        self.custody.get(&key)
    }

    /// Takes the acceptance of the content `expected_digest` at the time `at`, by whoever it is (D-072). An error changes
    /// nothing.
    pub fn adopt(&mut self, params: &V, actor: &Actor<'_>, at: &str) -> R<V> {
        let V::Obj(p) = params else { return Err(invalid()) };
        if p.keys().any(|k| !matches!(k.as_str(), "alignment" | "expected_digest" | "note")) || at.is_empty() {
            return Err(invalid());
        }
        if p.get("note").map(string).transpose()?.is_some_and(|n| n.len() > MAX_NOTE_BYTES) {
            return Err(EditError::with("invalid_params", text("note")));
        }
        let key = id(field(p, "alignment")?)?;
        let expected = Digest::parse(string(field(p, "expected_digest")?)?)
            .map_err(|_| EditError::with("invalid_params", text("expected_digest")))?;
        let a = self.model.get(&key);
        let now = a.map(Alignment::digest).or_else(|| self.frame_digest(key)).ok_or_else(missing)?;
        if now != expected {
            return Err(EditError::with("digest_mismatch", text(now.as_str())));
        }
        let mut stage = self.clone();
        let custody = stage.custody.entry(key).or_default();
        custody.lapsed = None;
        custody.adopted =
            Some(Adoption { by: actor.principal.into(), kind: actor.kind, at: at.into(), digest: expected });
        let result = obj([
            ("alignment", id_value(&key)),
            ("state", text("adopted")),
            ("adopted_by", text(actor.principal)),
            ("adopted_at", text(at)),
            ("adopted_digest", text(expected.as_str())),
        ]);
        // The event has the kind in its actor. Its result keeps the members that it had when only a person could
        // accept, so that every event from then reads back to the byte.
        stage.record(ADOPT_ALIGNMENT, None, params, &result, Some(actor))?;
        *self = stage;
        let V::Obj(mut result) = result else { return Err(invalid()) };
        result.insert("adopted_by_kind".into(), text(actor.kind.as_str()));
        Ok(V::Obj(result))
    }

    /// Takes a journaled adoption. Where branches come together, the alignment can have another content than the one
    /// that was looked at, or be gone. Then the adoption counts as not given, and everything stays readable.
    pub(crate) fn replay_adoption(&mut self, params: &V, actor: &Actor<'_>, at: &str, event: &[u8]) -> R<V> {
        let e = match self.adopt(params, actor, at) {
            Err(e) if matches!(e.code.as_str(), "digest_mismatch" | "not_found") => e,
            done => return done,
        };
        let V::Obj(p) = params else { return Err(invalid()) };
        let (key, digest) = (id(field(p, "alignment")?)?, string(field(p, "expected_digest")?)?);
        if self.model.get(&key).is_some() || self.frame(key).is_some() {
            let digest = Digest::parse(digest).map_err(|_| invalid())?;
            let given = Adoption { by: actor.principal.into(), kind: actor.kind, at: at.into(), digest };
            self.custody.entry(key).or_default().lapsed = Some(given);
        }
        self.journal.push(event.to_vec());
        Ok(obj([("alignment", id_value(&key)), ("not_given", text(&e.code))]))
    }

    /// `key` had the content `before` and was changed by `actor`, by which the content `more` went into it.
    pub(crate) fn changed(
        &mut self,
        key: Uuid,
        actor: Option<&Actor<'_>>,
        before: Digest,
        more: Option<(Uuid, Digest)>,
    ) -> R<()> {
        let a = self.model.get(&key).ok_or_else(missing)?;
        if more.is_none() && a.digest() == before {
            return Ok(());
        }
        let by = actor.map(|a| Change { by: a.principal.into(), kind: a.kind });
        self.custody.entry(key).or_default().changed = by;
        self.remade(key, before, more);
        Ok(())
    }

    /// Every alignment behind `key`, a result, a frame or an alignment, that stands in the way of releasing
    /// it, by ID (REQ-003). An unknown element is an error: it must not look released.
    pub fn release_block(&self, key: Uuid) -> R<Vec<Blocker>> {
        if !self.edges.contains(&key) {
            return Err(missing());
        }
        Ok(self.blockers(key).into_values().collect())
    }

    /// Who made `key`, an alignment or a frame. `None` for a frame of an earlier version, which did not record it.
    pub fn made_by(&self, key: Uuid) -> Option<Change> {
        let from = self.model.get(&key).map(|a| a.provenance());
        let from = from.map(|p| (p.principal().to_string(), p.kind()));
        let (by, kind) = from.or_else(|| self.frame(key)?.creator.clone())?;
        Some(Change { by, kind })
    }

    /// Who changed `key` last, if anybody did.
    pub fn changed_by(&self, key: Uuid) -> Option<&Change> {
        self.custody.get(&key)?.changed.as_ref()
    }

    /// What a read shows of who had a part in `key`, an alignment or a frame.
    pub(crate) fn shown_custody(&self, key: Uuid) -> V {
        let custody = self.custody.get(&key).cloned().unwrap_or_default();
        let now = self.model.get(&key).map(Alignment::digest).or_else(|| self.frame_digest(key));
        if now.is_none() {
            return V::Null;
        }
        let mut out = Fields::new();
        // Nobody recorded who made a frame of an earlier version.
        if let Some(Change { by, kind }) = self.made_by(key) {
            out.extend([("principal".into(), text(&by)), ("kind".into(), text(kind.as_str()))]);
        }
        out.extend(custody.session.map(|n| ("session".to_string(), text(&n.to_string()))));
        if let Some(c) = &custody.changed {
            out.extend([("changed_by".into(), text(&c.by)), ("changed_by_kind".into(), text(c.kind.as_str()))]);
        }
        if let Some(x) = &custody.lapsed {
            let given = [
                ("by", text(&x.by)),
                ("kind", text(x.kind.as_str())),
                ("at", text(&x.at)),
                ("digest", text(x.digest.as_str())),
            ];
            out.insert("adoption_not_given".into(), obj(given));
        }
        // It was for the content that there was then.
        if let Some(x) = custody.adopted.as_ref().filter(|x| Some(x.digest) == now) {
            out.extend([
                ("adopted_by".into(), text(&x.by)),
                ("adopted_by_kind".into(), text(x.kind.as_str())),
                ("adopted_at".into(), text(&x.at)),
            ]);
        }
        V::Obj(out)
    }
}
