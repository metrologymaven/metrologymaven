//! The trusted key set (spec node `PLAT.DEPLOY.UPDATE.KEYROT`).
//!
//! An installation starts with the release keys it was shipped with. A key-transition statement
//! (`KEYS.md`; DSSE, [`TRANSITION_PAYLOAD_TYPE`]) adds a key when an already trusted key signed it.
//! A statement names the new key by its fingerprint only, so the key itself comes from a list of
//! candidates, for example the ones an update bundle carries. A candidate needs no protection: it
//! counts only if its fingerprint is the one a trusted key signed for.

use crate::{text, Obj};
use fid_canon::{digest_bytes, parse_with_limits, CValue};
use fid_sign_core::{Envelope, Fingerprint, PublicKey};
use fid_types::Digest;
use semver::Version;
use std::collections::BTreeMap;
use std::fmt;

/// DSSE payload type of a key-transition statement.
pub const TRANSITION_PAYLOAD_TYPE: &str = "application/vnd.fid.key-transition+json";
/// Most statements in one extension.
pub const MAX_TRANSITIONS: usize = 64;
/// Largest statement envelope read.
pub const MAX_STATEMENT_BYTES: usize = 64 * 1024;
const FIELDS: [&str; 5] = ["class", "effective_from_version", "new_keyid", "old_keyid", "published_at"];

/// What a published key signs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyClass {
    Release,
    Nightly,
    Packaging,
}

/// A trusted key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedKey {
    pub key: PublicKey,
    /// The first version this key may sign for; `None` for a key the installation was shipped with.
    pub from_version: Option<Version>,
    /// The keys that lead to it, the shipped one first; empty for a shipped key.
    pub via: Vec<Fingerprint>,
}

/// The release keys an installation trusts, by fingerprint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeySet {
    keys: BTreeMap<Fingerprint, TrustedKey>,
}

/// What became of one statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionOutcome {
    /// It is valid and its key is trusted.
    Added,
    /// No trusted key named `old_keyid` signed it.
    UntrustedSigner,
    /// It is about a nightly or packaging key.
    WrongClass,
    /// It is not a key-transition statement.
    Malformed,
    /// It is valid, but the new key itself is not among the candidates.
    KeyMissing,
}

impl TransitionOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            TransitionOutcome::Added => "added",
            TransitionOutcome::UntrustedSigner => "untrusted_signer",
            TransitionOutcome::WrongClass => "wrong_class",
            TransitionOutcome::Malformed => "malformed",
            TransitionOutcome::KeyMissing => "key_missing",
        }
    }
}

/// The report of one statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionReport {
    pub statement_digest: Digest,
    pub outcome: TransitionOutcome,
    /// When the statement says it was published. Reported, never checked: there is no clock here.
    pub published_at: Option<String>,
}

/// More than [`MAX_TRANSITIONS`] statements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooManyTransitions(pub usize);

impl fmt::Display for TooManyTransitions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} key transitions, more than {MAX_TRANSITIONS}", self.0)
    }
}

impl std::error::Error for TooManyTransitions {}

struct Statement {
    envelope: Envelope,
    old: Fingerprint,
    new: Fingerprint,
    release: bool,
    from: Version,
    published_at: String,
}

fn read(bytes: &[u8]) -> Option<Statement> {
    if bytes.len() > MAX_STATEMENT_BYTES {
        return None;
    }
    let envelope = Envelope::from_json(bytes).ok()?;
    if envelope.payload_type != TRANSITION_PAYLOAD_TYPE {
        return None;
    }
    let CValue::Obj(o) = parse_with_limits(&envelope.payload, MAX_STATEMENT_BYTES, 4).ok()? else { return None };
    let o: &Obj = &o;
    if o.len() != FIELDS.len() || FIELDS.iter().any(|f| !o.contains_key(*f)) {
        return None;
    }
    let release = match text(o, "class", 16)? {
        "release" => true,
        "nightly" | "packaging" => false,
        _ => return None,
    };
    Some(Statement {
        old: Fingerprint::parse(text(o, "old_keyid", 64)?)?,
        new: Fingerprint::parse(text(o, "new_keyid", 64)?)?,
        release,
        from: Version::parse(text(o, "effective_from_version", 64)?).ok()?,
        published_at: text(o, "published_at", 64)?.to_string(),
        envelope,
    })
}

impl KeySet {
    /// The set of an installed version: its shipped keys of class `release`.
    pub fn from_installed(shipped: impl IntoIterator<Item = (KeyClass, PublicKey)>) -> KeySet {
        let release = shipped.into_iter().filter(|(class, _)| *class == KeyClass::Release);
        let trusted = |key: PublicKey| TrustedKey { key, from_version: None, via: Vec::new() };
        KeySet { keys: release.map(|(_, k)| (k.fingerprint(), trusted(k))).collect() }
    }

    /// The trusted keys, by fingerprint.
    pub fn keys(&self) -> &BTreeMap<Fingerprint, TrustedKey> {
        &self.keys
    }

    /// The set with every key that `statements` lead to. The result does not depend on the order
    /// of `statements` or `candidates`; the reports are in the order of the statements' digests.
    /// When two statements lead to one key, the lower first version counts. A key passes on no more
    /// than it holds: its successor signs nothing older than the key itself may sign.
    pub fn extend(
        &self,
        statements: &[Vec<u8>],
        candidates: &[PublicKey],
    ) -> Result<(KeySet, Vec<TransitionReport>), TooManyTransitions> {
        if statements.len() > MAX_TRANSITIONS {
            return Err(TooManyTransitions(statements.len()));
        }
        let candidates: BTreeMap<Fingerprint, &PublicKey> = candidates.iter().map(|k| (k.fingerprint(), k)).collect();
        let sorted: BTreeMap<Digest, Option<Statement>> =
            statements.iter().map(|b| (Digest::from_bytes(digest_bytes(b).0), read(b))).collect();
        let mut set = self.clone();
        // Each pass adds at least one key or is the last.
        loop {
            let mut grown = false;
            for s in sorted.values().flatten().filter(|s| s.release) {
                let Some(signer) = set.keys.get(&s.old).filter(|k| signed_by(s, &k.key)) else { continue };
                let mut via = signer.via.clone();
                via.push(s.old.clone());
                let from = match &signer.from_version {
                    Some(v) if *v > s.from => v.clone(),
                    _ => s.from.clone(),
                };
                match set.keys.get_mut(&s.new) {
                    Some(known) => {
                        // A shipped key (no first version) stays as it is.
                        if known.from_version.as_ref().is_some_and(|v| from < *v) {
                            known.from_version = Some(from);
                            grown = true;
                        }
                    }
                    None => {
                        if let Some(key) = candidates.get(&s.new) {
                            let key = TrustedKey { key: (*key).clone(), from_version: Some(from), via };
                            set.keys.insert(s.new.clone(), key);
                            grown = true;
                        }
                    }
                }
            }
            if !grown {
                break;
            }
        }
        let outcome = |s: &Statement| match set.keys.get(&s.old) {
            _ if !s.release => TransitionOutcome::WrongClass,
            Some(k) if signed_by(s, &k.key) => match set.keys.contains_key(&s.new) {
                true => TransitionOutcome::Added,
                false => TransitionOutcome::KeyMissing,
            },
            _ => TransitionOutcome::UntrustedSigner,
        };
        let reports = sorted.iter().map(|(digest, s)| TransitionReport {
            statement_digest: *digest,
            outcome: s.as_ref().map_or(TransitionOutcome::Malformed, outcome),
            published_at: s.as_ref().map(|s| s.published_at.clone()),
        });
        let reports = reports.collect();
        Ok((set, reports))
    }
}

fn signed_by(s: &Statement, key: &PublicKey) -> bool {
    fid_sign_core::verify(&s.envelope, key).is_ok()
}
