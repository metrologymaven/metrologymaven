//! Human adoption binds the digest of the precise proposed version.
use super::*;
pub const COMMAND: &str = "migrate.adopt_form_map@1";
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Provenance {
    Human,
    Proposed { agent: String, session: String },
    Adopted { by: String, at: String, digest: Digest },
}
impl Provenance {
    pub(super) fn value(&self) -> CValue {
        match self {
            Self::Human => obj([("state", s("human"))]),
            Self::Proposed { agent, session } => {
                obj([("state", s("proposed")), ("agent", s(agent)), ("session", s(session))])
            }
            Self::Adopted { by, at, digest } => {
                obj([("state", s("adopted")), ("by", s(by)), ("at", s(at)), ("digest", s(digest.as_str()))])
            }
        }
    }
}
impl Store {
    pub fn form_map_release_block<'v>(&self, v: &'v Version) -> Result<Option<(&'v Version, &'static str)>> {
        Ok(matches!(self.draft(v)?.provenance, Provenance::Proposed { .. }).then_some((v, "proposed")))
    }
    pub fn adopt_form_map(&mut self, actor: &Actor, v: &Version, expected: &Digest, at: &str) -> Result<Version> {
        let Actor::Human { user } = actor else { return Err("adopter_not_human".into()) };
        let mut d = self.draft(v)?.clone();
        if &d.form.digest != expected {
            return Err("digest_mismatch".into());
        }
        if !matches!(d.provenance, Provenance::Proposed { .. }) {
            return Err("not_proposed".into());
        }
        d.provenance = Provenance::Adopted { by: user.clone(), at: at.into(), digest: *expected };
        self.save(d, COMMAND)
    }
}
