//! Project-scoped lookup of VIZ artifacts. The host indexes the journaled
//! NamedView and capture records. RPT checks their links and CAS integrity
//! without depending on a renderer or reconstructing the scene.

use crate::bind::GenMetadata;
use fid_project::Uuid;
use fid_store::cas::{Address, BlobStore};
use fid_types::Digest;
use std::collections::BTreeMap;

/// A verified capture of a specific revision of a saved view in this project.
pub trait ViewArtifacts {
    fn project(&self) -> Uuid;

    /// Returns the state and capture-manifest digests only if the live view
    /// and capture agree and all three objects are still available.
    fn verify(&self, view: &Uuid, snapshot: &Digest) -> Option<(Digest, Digest)>;
}

/// Identity fields decoded by the host's VIZ manifest reader. The report
/// layer does not prescribe a VIZ wire format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManifestLinks {
    pub project: Uuid,
    pub view: Uuid,
    pub view_digest: Digest,
    pub image_digest: Digest,
}

/// A snapshot of the project's VIZ index at one journal head.
pub struct ProjectViews<'a> {
    pub cas: &'a BlobStore,
    pub project: Uuid,
    /// Trusted VIZ parser for the verified manifest bytes. Invalid or
    /// unsupported manifests must return `None`.
    pub parse_manifest: &'a dyn Fn(&[u8]) -> Option<ManifestLinks>,
    /// Live NamedView ID to its ViewState digest.
    pub views: &'a BTreeMap<Uuid, Digest>,
    /// (NamedView ID, ViewState digest, image digest) to capture-manifest digest.
    pub captures: &'a BTreeMap<(Uuid, Digest, Digest), Digest>,
    /// Raw SHA-256 to CAS location. For chunked data the location refers to
    /// a chunk manifest, whose digest differs from the digest of the PNG.
    pub addresses: &'a BTreeMap<Digest, Address>,
}

impl ProjectViews<'_> {
    fn verified(&self, digest: &Digest) -> Option<Vec<u8>> {
        let address = self.addresses.get(digest)?;
        if address.size() == 0 || address.size() > crate::balloon::sheet::store::MAX_CAS_READ_BYTES {
            return None;
        }
        let bytes = self.cas.get(address).ok()?;
        (Digest::from_bytes(fid_canon::digest_bytes(&bytes).0) == *digest).then_some(bytes)
    }
}

impl ViewArtifacts for ProjectViews<'_> {
    fn project(&self) -> Uuid {
        self.project
    }

    fn verify(&self, view: &Uuid, snapshot: &Digest) -> Option<(Digest, Digest)> {
        let state = *self.views.get(view)?;
        let manifest = *self.captures.get(&(*view, state, *snapshot))?;
        let links = (self.parse_manifest)(&self.verified(&manifest)?)?;
        let expected =
            ManifestLinks { project: self.project, view: *view, view_digest: state, image_digest: *snapshot };
        (links == expected && self.verified(&state).is_some() && self.has_snapshot(snapshot))
            .then_some((state, manifest))
    }
}

impl GenMetadata for ProjectViews<'_> {
    fn view_state_digest(&self, view_id: &Uuid) -> Option<Digest> {
        self.views.get(view_id).copied()
    }

    fn has_snapshot(&self, digest: &Digest) -> bool {
        self.verified(digest).is_some_and(|bytes| bytes.starts_with(b"\x89PNG\r\n\x1a\n"))
    }
}
