//! Who stands behind an alignment (spec node `ALN.MODEL.ADOPT`, CONSTITUTION C5).
//!
//! What an agent or a script makes or changes is `proposed`. Only a person takes it over, with
//! `align.adopt_alignment@1` and the content digest that the person looked at. The adoption holds for that
//! content: any later change makes the alignment `proposed` again, whoever makes it.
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
use std::collections::{BTreeMap, BTreeSet};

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
}

/// An alignment that stands in the way of a release (REQ-003).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocker {
    pub alignment: Uuid,
    /// Nobody has adopted the content it has now.
    pub proposed: bool,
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
        let a = self.model.get(&key).ok_or_else(missing)?;
        if a.digest() != expected {
            return Err(EditError::with("digest_mismatch", text(a.digest().as_str())));
        }
        let mut stage = self.clone();
        stage.set_state(key, None, ProvenanceState::Adopted)?;
        let custody = stage.custody.entry(key).or_default();
        custody.adopted = Some(Adoption { by: actor.principal.into(), at: at.into(), digest: expected });
        let result = obj([
            ("alignment", id_value(&key)),
            ("state", text(ProvenanceState::Adopted.as_str())),
            ("adopted_by", text(actor.principal)),
            ("adopted_at", text(at)),
            ("adopted_digest", text(expected.as_str())),
        ]);
        stage.record(ADOPT_ALIGNMENT, None, params, &result, Some(actor))?;
        *self = stage;
        Ok(result)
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

    /// `key` was changed. By an agent it is a proposal of that agent now. By a person a proposal stays one,
    /// and an adoption ends, because it was for the content before. `unadopted` says that something nobody
    /// had adopted went into the change.
    pub(crate) fn changed(&mut self, key: Uuid, actor: Option<&Actor<'_>>, unadopted: bool) -> R<()> {
        let state = self.model.get(&key).ok_or_else(missing)?.provenance().state();
        let agent = actor.filter(|by| by.kind == PrincipalKind::Agent);
        if let Some(by) = agent {
            self.custody.insert(key, Custody { session: by.session, adopted: None });
        } else if state != ProvenanceState::Human {
            self.custody.entry(key).or_default().adopted = None;
        }
        if agent.is_some() || unadopted || state != ProvenanceState::Human {
            self.set_state(key, agent, ProvenanceState::Proposed)?;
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

    /// What blocks `key`: all it depends on, the alignments that frames were taken from, the frames that
    /// locks are named in, and what is known of alignments that are deleted since.
    pub(crate) fn blockers(&self, key: Uuid) -> BTreeMap<Uuid, Blocker> {
        let tree = self.tree().ok();
        let (mut next, mut seen, mut out) = (vec![key], BTreeSet::new(), BTreeMap::new());
        while let Some(k) = next.pop() {
            if !seen.insert(k) {
                continue;
            }
            next.extend(self.edges.inputs_of(&k).into_iter().flatten().copied());
            if let Some(f) = self.frame(k) {
                next.extend(f.source.as_ref().map(|s| s.id));
                out.extend(f.gone.iter().map(|b| (b.alignment, b.clone())));
            }
            let Some(a) = self.model.get(&k) else { continue };
            next.extend(self.lock_frame_of(k, tree.as_ref()));
            let status = Some(a.status()).filter(|s| {
                matches!(s, AlignmentStatus::NotConverged | AlignmentStatus::Ambiguous | AlignmentStatus::Failed)
            });
            let blocker = Blocker { alignment: k, proposed: self.is_proposed(a), status };
            if blocker.proposed || blocker.status.is_some() {
                out.insert(k, blocker);
            }
        }
        out
    }

    /// Whether what `key` gives to an alignment that is moved away from it was never adopted.
    pub(crate) fn gives_unadopted(&self, key: Uuid) -> bool {
        self.model.get(&key).is_some_and(|a| self.is_proposed(a))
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
                out.insert("adopted_at".into(), text(&x.at));
            }
        }
        V::Obj(out)
    }
}
