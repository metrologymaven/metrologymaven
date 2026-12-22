//! Adoption binds the digest of the precise proposed version. Anybody may adopt (D-072), and the record says who
//! did: a person, an agent or a script.
use super::*;
pub const COMMAND: &str = "migrate.adopt_form_map@1";
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Provenance {
    Human,
    /// `kind` is what `agent` is. Records of earlier versions do not say it.
    Proposed {
        agent: String,
        session: String,
        kind: Option<PrincipalKind>,
    },
    Adopted {
        by: String,
        at: String,
        digest: Digest,
        kind: Option<PrincipalKind>,
    },
}
impl Provenance {
    pub(super) fn value(&self) -> CValue {
        let (mut value, kind) = match self {
            Self::Human => (obj([("state", s("human"))]), &None),
            Self::Proposed { agent, session, kind } => {
                (obj([("state", s("proposed")), ("agent", s(agent)), ("session", s(session))]), kind)
            }
            Self::Adopted { by, at, digest, kind } => {
                (obj([("state", s("adopted")), ("by", s(by)), ("at", s(at)), ("digest", s(digest.as_str()))]), kind)
            }
        };
        if let (Obj(value), Some(kind)) = (&mut value, kind) {
            value.insert("kind".into(), s(kind.as_str()));
        }
        value
    }
}
impl Store {
    pub fn form_map_release_block<'v>(&self, v: &'v Version) -> Result<Option<(&'v Version, &'static str)>> {
        Ok(matches!(self.draft(v)?.provenance, Provenance::Proposed { .. }).then_some((v, "proposed")))
    }
    pub fn adopt_form_map(&mut self, actor: &Actor, v: &Version, expected: &Digest, at: &str) -> Result<Version> {
        let mut d = self.draft(v)?.clone();
        if &d.form.digest != expected {
            return Err("digest_mismatch".into());
        }
        if !matches!(d.provenance, Provenance::Proposed { .. }) {
            return Err("not_proposed".into());
        }
        d.provenance =
            Provenance::Adopted { by: actor.name().into(), at: at.into(), digest: *expected, kind: Some(actor.kind()) };
        self.save(d, COMMAND)
    }
}
