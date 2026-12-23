//! An adoption binds the digest of the precise proposed version. A person, an agent or a script may adopt
//! (D-072), and the version says which of them it was.
use super::*;
use fid_types::PrincipalKind;
pub const COMMAND: &str = "migrate.adopt_form_map@1";
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Provenance {
    Human,
    /// Of an agent, which has a session, or of a script, which has none.
    Proposed {
        by: String,
        session: Option<String>,
    },
    Adopted {
        by: String,
        kind: PrincipalKind,
        at: String,
        digest: Digest,
    },
}
impl Provenance {
    pub(super) fn value(&self) -> CValue {
        match self {
            Self::Human => obj([("state", s("human"))]),
            Self::Proposed { by, session: Some(session) } => {
                obj([("state", s("proposed")), ("agent", s(by)), ("session", s(session))])
            }
            Self::Proposed { by, session: None } => obj([("state", s("proposed")), ("script", s(by))]),
            // Until D-072 only a person could adopt, and versions from then do not name the kind.
            Self::Adopted { by, kind, at, digest } => {
                let mut o = BTreeMap::from([
                    ("state".to_string(), s("adopted")),
                    ("by".to_string(), s(by)),
                    ("at".to_string(), s(at)),
                    ("digest".to_string(), s(digest.as_str())),
                ]);
                if *kind != PrincipalKind::Human {
                    o.insert("kind".to_string(), s(kind.as_str()));
                }
                Obj(o)
            }
        }
    }
}
impl Store {
    pub fn form_map_release_block<'v>(&self, v: &'v Version) -> Result<Option<(&'v Version, &'static str)>> {
        Ok(matches!(self.draft(v)?.provenance, Provenance::Proposed { .. }).then_some((v, "proposed")))
    }
    pub fn adopt_form_map(&mut self, actor: &Actor, v: &Version, expected: &Digest, at: &str) -> Result<Version> {
        let (by, kind) = match actor {
            Actor::Human { user } => (user, PrincipalKind::Human),
            Actor::Agent { agent, .. } => (agent, PrincipalKind::Agent),
            Actor::Script { user } => (user, PrincipalKind::Script),
        };
        let mut d = self.draft(v)?.clone();
        if &d.form.digest != expected {
            return Err("digest_mismatch".into());
        }
        if !matches!(d.provenance, Provenance::Proposed { .. }) {
            return Err("not_proposed".into());
        }
        d.provenance = Provenance::Adopted { by: by.clone(), kind, at: at.into(), digest: *expected };
        self.save(d, COMMAND)
    }
}
