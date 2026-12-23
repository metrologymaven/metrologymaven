//! The active alignment of a project (spec node `ALN.MODEL.ACTIVE`): the pointer that
//! `align.set_active@1` moves, and the stamp an evaluation takes from it.
//!
//! A result keeps the stamp it was evaluated with. Moving the pointer touches no element, no edge and no
//! state, so nothing evaluated before changes (REQ-005). Deleting the active alignment clears the
//! pointer.

use crate::{
    adopt::Change,
    doubts,
    element::{id_value, obj, transform_value},
    rps_run::Actor,
    runs::{COARSE_WARNING, POOR_FIT},
    statement::FITS_ANOTHER_WAY,
    workspace::{graph, id, invalid, missing, string, EditError, Fields, Workspace, R},
    AlignmentStatus,
};
use fid_canon::CValue as V;
use fid_types::Digest;
use fid_uuid::Uuid;

/// Registry command ID and journal name of the pointer change.
pub const SET_ACTIVE: &str = "align.set_active@1";

/// What a result stores about the alignment it was evaluated in (REQ-003, REQ-006).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlignmentStamp {
    pub alignment: Uuid,
    pub digest: Digest,
    /// Carried as it is: `not_converged`, `ambiguous` and `outdated` have to show on the result.
    pub status: AlignmentStatus,
    /// Digest of the canonical JSON of the transform composed to the root.
    pub root_transform_digest: Digest,
    /// A rough start (ALN.PRE.PAIRS REQ-006): the result carries [`COARSE_WARNING`].
    pub coarse: bool,
    /// The automatic search left the scan far from its reference: the result carries [`POOR_FIT`].
    pub poor_fit: bool,
    /// The part is known to fit in another way about as well: the result carries [`FITS_ANOTHER_WAY`].
    pub fits_another_way: bool,
    /// The place comes from a 3-2-1 of version 1.0.0: the result carries [`crate::OLD_321_ORIGIN`].
    pub old_origin: bool,
    /// See [`crate::doubts`]: a motion that is weakly held, a scan of a small part, a fit that could not be checked.
    pub weakly_held: bool,
    pub covers_part: bool,
    pub not_checked: bool,
}

impl AlignmentStamp {
    /// The warnings the result has to show.
    pub fn warnings(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.coarse {
            out.push(COARSE_WARNING);
        }
        if self.poor_fit {
            out.push(POOR_FIT);
        }
        if self.fits_another_way {
            out.push(FITS_ANOTHER_WAY);
        }
        if self.old_origin {
            out.push(crate::OLD_321_ORIGIN);
        }
        let more = [
            (self.weakly_held, doubts::WEAKLY_HELD),
            (self.covers_part, doubts::COVERS_PART),
            (self.not_checked, doubts::NOT_CHECKED),
        ];
        out.extend(more.into_iter().filter(|m| m.0).map(|m| m.1));
        out
    }
    pub fn to_value(&self) -> V {
        obj([
            ("alignment", id_value(&self.alignment)),
            ("digest", V::Str(self.digest.as_str().into())),
            ("status", V::Str(self.status.as_str().into())),
            ("root_transform_digest", V::Str(self.root_transform_digest.as_str().into())),
            ("warnings", V::Arr(self.warnings().into_iter().map(|w| V::Str(w.into())).collect())),
        ])
    }
}

impl Workspace {
    pub fn active(&self) -> Option<Uuid> {
        self.active
    }

    pub(crate) fn set_active(&mut self, p: &Fields, actor: Option<&Actor<'_>>) -> R<V> {
        let (Some(v), 1) = (p.get("alignment"), p.len()) else { return Err(invalid()) };
        let next = if string(v)? == "none" { None } else { Some(id(v)?) };
        if let Some(key) = next {
            if self.model.get(&key).ok_or_else(missing)?.status() == AlignmentStatus::Failed {
                return Err(EditError::with("alignment_failed", id_value(&key)));
            }
        }
        let previous = std::mem::replace(&mut self.active, next);
        self.active_by = actor.map(|a| Change { by: a.principal.into(), kind: a.kind });
        let shown = |id: Option<Uuid>| id.as_ref().map_or(V::Null, id_value);
        Ok(obj([("previous", shown(previous)), ("active", shown(next))]))
    }

    /// The stamp of an evaluation that starts now. Without an active alignment there is none, which is
    /// `no_active_alignment` for an evaluation that needs one (REQ-004).
    pub fn stamp_for_evaluation(&self, needs_alignment: bool) -> R<Option<AlignmentStamp>> {
        match self.active {
            Some(key) => self.stamp(key).map(Some),
            None if needs_alignment => Err(EditError::new("no_active_alignment")),
            None => Ok(None),
        }
    }

    /// The stamp of an evaluation in the alignment `key`, active or not.
    pub fn stamp(&self, key: Uuid) -> R<AlignmentStamp> {
        let a = self.model.get(&key).ok_or_else(missing)?;
        let root = crate::compose_to_root(&self.model, key).map_err(|e| EditError::new(e.code()))?;
        let digest = fid_canon::digest(&transform_value(&root)).map_err(graph)?;
        Ok(AlignmentStamp {
            alignment: key,
            digest: a.digest(),
            status: a.status(),
            root_transform_digest: Digest::from_bytes(digest.0),
            coarse: self.is_coarse(key),
            poor_fit: self.is_poor_fit(key),
            fits_another_way: self.fits_another_way(key),
            old_origin: self.has_old_origin(key),
            weakly_held: self.has_doubt(key, doubts::WEAKLY_HELD),
            covers_part: self.has_doubt(key, doubts::COVERS_PART),
            not_checked: self.has_doubt(key, doubts::NOT_CHECKED),
        })
    }
}
