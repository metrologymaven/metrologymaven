//! Who stands behind an alignment (spec node `ALN.MODEL.ADOPT`, CONSTITUTION C5).
//!
//! What an agent or a script makes or changes is `proposed`. Only a person takes it over, with
//! `align.adopt_alignment@1` and the content digest that the person looked at. The adoption holds for that
//! content and for what went into it: any later change by an agent makes the alignment `proposed` again, and one
//! by a person ends the adoption.
//!
//! [`Workspace::release_block`] tells a release command what still stands in its way.

use crate::{
    element::{id_value, obj},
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

/// A person's adoption of an alignment (REQ-004).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adoption {
    pub by: String,
    /// UTC, RFC 3339.
    pub at: String,
    /// The content that was adopted.
    pub digest: Digest,
}

/// What the project knows about the provenance of an alignment besides the element itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Custody {
    /// The session of the agent that made or last changed it (REQ-001).
    pub session: Option<u64>,
    pub adopted: Option<Adoption>,
    /// An adoption that is in the journal but not given, because the alignment has another content there.
    pub lapsed: Option<Adoption>,
}

/// An alignment or a named frame that stands in the way of a release (REQ-003). It can be one that is deleted, or a content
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

    /// Takes a person's adoption of the content `expected_digest` at the time `at`. An error changes nothing.
    pub fn adopt(&mut self, params: &V, actor: &Actor<'_>, at: &str) -> R<V> {
        let V::Obj(p) = params else { return Err(invalid()) };
        if actor.kind != PrincipalKind::Human {
            return Err(EditError::new("adopter_not_human"));
        }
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
        if a.is_some() {
            stage.set_state(key, None, ProvenanceState::Adopted)?;
        }
        let custody = stage.custody.entry(key).or_default();
        custody.lapsed = None;
        custody.adopted = Some(Adoption { by: actor.principal.into(), at: at.into(), digest: expected });
        let result = obj([
            ("alignment", id_value(&key)),
            ("state", text(ProvenanceState::Adopted.as_str())),
            ("adopted_by", text(actor.principal)),
            ("adopted_at", text(at)),
            ("adopted_digest", text(expected.as_str())),
        ]);
        stage.accept(key);
        stage.touched_by_a_person(key);
        stage.record(ADOPT_ALIGNMENT, None, params, &result, Some(actor))?;
        *self = stage;
        Ok(result)
    }

    /// Takes a journaled adoption. Where branches come together, the alignment can have another content than
    /// the person looked at, or be gone. Then the adoption counts as not given, and everything stays readable:
    /// nobody stands behind the content, so it blocks a release until somebody adopts it.
    pub(crate) fn replay_adoption(&mut self, params: &V, actor: &Actor<'_>, at: &str, event: &[u8]) -> R<V> {
        let e = match self.adopt(params, actor, at) {
            Err(e) if matches!(e.code.as_str(), "digest_mismatch" | "not_found") => e,
            done => return done,
        };
        let V::Obj(p) = params else { return Err(invalid()) };
        let (key, digest) = (id(field(p, "alignment")?)?, string(field(p, "expected_digest")?)?);
        if self.model.get(&key).is_some() || self.frame(key).is_some() {
            let digest = Digest::parse(digest).map_err(|_| invalid())?;
            let given = Adoption { by: actor.principal.into(), at: at.into(), digest };
            self.custody.entry(key).or_default().lapsed = Some(given);
        }
        self.journal.push(event.to_vec());
        Ok(obj([("alignment", id_value(&key)), ("not_given", text(&e.code))]))
    }

    /// `key` has the parameters of the definitions `from`. Where nobody stands behind those, it is a proposal, also
    /// when a person recalled it.
    pub(crate) fn takes_numbers(
        &mut self,
        key: Uuid,
        from: std::collections::BTreeSet<crate::lineage::Version>,
    ) -> R<()> {
        if self.numbers_from(key, from) {
            self.set_state(key, None, ProvenanceState::Proposed)?;
        }
        Ok(())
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

    /// `key` had the content `before` and was changed, by which the content `more` went into it. By an agent it
    /// is a proposal of that agent now. By a person a proposal stays one, and an adoption ends with the content
    /// it was for. What a person made stays that person's, unless something nobody adopted went into it.
    pub(crate) fn changed(
        &mut self,
        key: Uuid,
        actor: Option<&Actor<'_>>,
        before: Digest,
        more: Option<(Uuid, Digest)>,
    ) -> R<()> {
        if actor.is_some_and(|by| by.kind == PrincipalKind::Human) {
            self.touched_by_a_person(key);
        }
        let a = self.model.get(&key).ok_or_else(missing)?;
        let agent = actor.filter(|by| by.kind == PrincipalKind::Agent);
        if agent.is_none() && more.is_none() && a.digest() == before {
            return Ok(());
        }
        let own = a.provenance().kind() == PrincipalKind::Human && a.provenance().state() != ProvenanceState::Proposed;
        if let Some(by) = agent {
            self.custody.insert(key, Custody { session: by.session, ..Default::default() });
        } else {
            self.custody.entry(key).or_default().adopted = None;
        }
        let state = if agent.is_none() && own { ProvenanceState::Human } else { ProvenanceState::Proposed };
        self.set_state(key, agent, state)?;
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

    /// Whether a frame that nobody stands behind has a part in the place of the frame `key`, also one that is gone.
    pub fn frame_unadopted(&self, key: Uuid) -> bool {
        self.took_unadopted_frame(key)
            || self.behind(key).into_iter().any(|k| self.frame(k).is_some() && !self.frame_accepted(k))
    }

    /// What a read shows of the provenance of `key`, an alignment or a frame.
    pub(crate) fn shown_custody(&self, key: Uuid) -> V {
        let mut custody = self.custody.get(&key).cloned().unwrap_or_default();
        let (state, by) = if let Some(a) = self.model.get(&key) {
            let from = a.provenance();
            let state = if self.is_proposed(a) { "proposed" } else { from.state().as_str() };
            (state, Some((from.principal().to_string(), from.kind())))
        } else if let Some(f) = self.frame(key) {
            // An adoption was for the content that the frame had then.
            let now = self.frame_digest(key);
            custody.adopted = custody.adopted.filter(|x| Some(x.digest) == now);
            let state = match &f.creator {
                _ if custody.adopted.is_some() => "adopted",
                Some((_, PrincipalKind::Human)) => "human",
                // Moved since it was adopted, and by nothing that nobody stands behind.
                _ if self.frame_accepted(key) && !self.gives_unadopted(key) => "adopted",
                Some(_) => "proposed",
                None => "not_known",
            };
            (state, f.creator.clone())
        } else {
            return V::Null;
        };
        let mut out = Fields::from([("state".to_string(), text(state))]);
        if let Some((principal, kind)) = by {
            out.extend([("principal".into(), text(&principal)), ("kind".into(), text(kind.as_str()))]);
        }
        {
            let c = &custody;
            out.extend(c.session.map(|n| ("session".to_string(), text(&n.to_string()))));
            if let Some(x) = &c.lapsed {
                let given = [("by", text(&x.by)), ("at", text(&x.at)), ("digest", text(x.digest.as_str()))];
                out.insert("adoption_not_given".into(), obj(given));
            }
            if let Some(x) = &c.adopted {
                out.insert("adopted_by".into(), text(&x.by));
                out.insert("adopted_at".into(), text(&x.at));
            }
        }
        V::Obj(out)
    }
}
