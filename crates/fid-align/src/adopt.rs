//! Who stands behind an alignment (spec node `ALN.MODEL.ADOPT`, CONSTITUTION C5).
//!
//! What an agent or a script makes or changes is `proposed` until somebody takes it over, with
//! `align.adopt_alignment@1` and the content digest that they looked at. A person, an agent or a script may do
//! that (D-072), and the record says which of them it was. The adoption holds for that content and for what went
//! into it: any later change by an agent or a script makes the alignment `proposed` again, and one by a person
//! ends the adoption.
//!
//! [`Workspace::release_block`] tells a release command what still stands in its way.

use crate::{
    element::id_value,
    rps_run::Actor,
    workspace::{field, id, invalid, missing, string, text, EditError, Fields, Workspace, R},
    Alignment, AlignmentStatus, PrincipalKind, Provenance, ProvenanceState,
};
use fid_canon::CValue as V;
use fid_types::Digest;
use fid_uuid::Uuid;

/// Registry command ID and journal name of the adoption.
pub const ADOPT_ALIGNMENT: &str = "align.adopt_alignment@1";
/// Longest note of an adoption, in bytes.
pub const MAX_NOTE_BYTES: usize = 1024;

/// The adoption of an alignment (REQ-004).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adoption {
    pub by: String,
    pub kind: PrincipalKind,
    /// UTC, RFC 3339.
    pub at: String,
    /// The content that was adopted.
    pub digest: Digest,
}

/// What the project knows about the provenance of an alignment besides the element itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Custody {
    /// The session of the agent that made or last changed it (REQ-001). A person and a script have none.
    pub session: Option<u64>,
    pub adopted: Option<Adoption>,
}

/// An alignment that stands in the way of a release (REQ-003). It can be one that is deleted, or a content
/// that the alignment no longer has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocker {
    pub alignment: Uuid,
    /// Nobody has adopted a content of it that went into the element.
    pub proposed: bool,
    /// The block is about the content that the alignment has now. Otherwise it is about an earlier one, and
    /// adopting the alignment does not clear it: what was made from that content has to be made again, or be
    /// adopted itself.
    pub current: bool,
    /// `not_converged`, `ambiguous` or `failed`.
    pub status: Option<AlignmentStatus>,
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

impl Workspace {
    pub fn custody(&self, key: Uuid) -> Option<&Custody> {
        self.custody.get(&key)
    }

    /// Whether nobody stands behind the content that `a` has now.
    fn is_proposed(&self, a: &Alignment) -> bool {
        match a.provenance().state() {
            ProvenanceState::Human => false,
            ProvenanceState::Proposed => true,
            ProvenanceState::Adopted => {
                let adopted = self.custody.get(&a.id()).and_then(|c| c.adopted.as_ref());
                adopted.is_none_or(|x| x.digest != a.digest())
            }
        }
    }

    /// Takes the adoption of the content `expected_digest` by `actor` at the time `at`. An error changes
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
        let a = self.model.get(&key).ok_or_else(missing)?;
        if a.digest() != expected {
            return Err(EditError::with("digest_mismatch", text(a.digest().as_str())));
        }
        let mut stage = self.clone();
        stage.set_state(key, None, ProvenanceState::Adopted)?;
        let custody = stage.custody.entry(key).or_default();
        custody.adopted =
            Some(Adoption { by: actor.principal.into(), kind: actor.kind, at: at.into(), digest: expected });
        let mut result = Fields::from([
            ("alignment".to_string(), id_value(&key)),
            ("state".into(), text(ProvenanceState::Adopted.as_str())),
            ("adopted_by".into(), text(actor.principal)),
            ("adopted_at".into(), text(at)),
            ("adopted_digest".into(), text(expected.as_str())),
        ]);
        stage.accept(key);
        // The event has the kind in its actor. Its result keeps the members it had when only a person could
        // adopt, so that every event from then reads back to the byte.
        stage.record(ADOPT_ALIGNMENT, None, params, &V::Obj(result.clone()), Some(actor))?;
        result.insert("adopted_by_kind".into(), text(actor.kind.as_str()));
        *self = stage;
        Ok(V::Obj(result))
    }

    /// Sets the state of `key`, and with `actor` who it is from.
    fn set_state(&mut self, key: Uuid, actor: Option<&Actor<'_>>, state: ProvenanceState) -> R<()> {
        let a = self.model.get(&key).ok_or_else(missing)?;
        let from = a.provenance();
        let (principal, kind) = actor.map_or((from.principal(), from.kind()), |by| (by.principal, by.kind));
        let provenance = Provenance::new(principal, kind, state).map_err(|e| EditError::new(e.code()))?;
        let updated = a.with_provenance(provenance);
        self.model.replace_alignment(updated).map_err(|e| EditError::new(e.code()))
    }

    /// `key` had the content `before` and was changed, by which the content `more` went into it. By an agent or a
    /// script it is a proposal of theirs now. By a person a proposal stays one, and an adoption ends with the content
    /// it was for. What a person made stays that person's, unless something nobody adopted went into it.
    pub(crate) fn changed(
        &mut self,
        key: Uuid,
        actor: Option<&Actor<'_>>,
        before: Digest,
        more: Option<(Uuid, Digest)>,
    ) -> R<()> {
        let a = self.model.get(&key).ok_or_else(missing)?;
        let program = actor.filter(|by| by.kind != PrincipalKind::Human);
        if program.is_none() && more.is_none() && a.digest() == before {
            return Ok(());
        }
        let own = a.provenance().kind() == PrincipalKind::Human && a.provenance().state() != ProvenanceState::Proposed;
        if let Some(by) = program {
            self.custody.insert(key, Custody { session: by.session, adopted: None });
        } else {
            self.custody.entry(key).or_default().adopted = None;
        }
        let state = if program.is_none() && own { ProvenanceState::Human } else { ProvenanceState::Proposed };
        self.set_state(key, program, state)?;
        self.remade(key, before, more);
        if state == ProvenanceState::Human && self.gives_unadopted(key) {
            self.set_state(key, None, ProvenanceState::Proposed)?;
            self.remade(key, before, more);
        }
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

    /// What a read shows of the provenance of `key`.
    pub(crate) fn shown_custody(&self, key: Uuid) -> V {
        let Some(a) = self.model.get(&key) else { return V::Null };
        let from = a.provenance();
        let mut out: Fields = [
            ("state".to_string(), text(if self.is_proposed(a) { "proposed" } else { from.state().as_str() })),
            ("principal".into(), text(from.principal())),
            ("kind".into(), text(from.kind().as_str())),
        ]
        .into();
        if let Some(c) = self.custody.get(&key) {
            out.extend(c.session.map(|n| ("session".to_string(), text(&n.to_string()))));
            if let Some(x) = &c.adopted {
                out.insert("adopted_by".into(), text(&x.by));
                out.insert("adopted_by_kind".into(), text(x.kind.as_str()));
                out.insert("adopted_at".into(), text(&x.at));
            }
        }
        V::Obj(out)
    }
}
