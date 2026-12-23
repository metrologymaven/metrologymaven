//! What a refusal says when the disk is full: to make room, and whether something was saved.
//!
//! The parts that write say what the system told them, `sqlite: disk I/O error` or `append_failed`. Nobody
//! reads a full disk out of that, so the host looks and adds it.

use fid_bus_api::ApiError;

use crate::HostError;
use std::path::Path;

/// Below this a disk counts as full: the journal and the store need this much for one small entry.
#[cfg(unix)]
const NEEDED: u64 = 1 << 20;

/// Whether the disk with `folder` has no room, as far as this system says.
#[cfg(unix)]
fn is_full(folder: &Path) -> bool {
    // Of a folder that is not made yet, the one that it goes into.
    let there = folder.ancestors().find(|p| p.is_dir());
    there.and_then(|p| rustix::fs::statvfs(p).ok()).is_some_and(|s| s.f_bavail.saturating_mul(s.f_frsize) < NEEDED)
}

/// Only what the failed call said itself tells it here.
#[cfg(not(unix))]
fn is_full(_: &Path) -> bool {
    false
}

/// What a caller has saved when its command fails with an error of the storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Saved {
    Nothing,
    /// The storage could not say whether the change is in the journal.
    Unknown,
}

/// What to add to `detail`, the text of an error of the storage, if one of the `places` (what it is, and
/// its folder) has no room.
fn advice(detail: &str, places: &[(String, &Path)], saved: Saved) -> Option<String> {
    // The journal says itself what to do and what became of the step. A second sentence could say the opposite.
    if ["not saved", "not certain"].iter().any(|word| detail.contains(word)) {
        return None;
    }
    let place = places.iter().find(|(_, folder)| is_full(folder)).map(|(what, _)| what.as_str());
    let said = ["StorageFull", "disk is full"].iter().any(|word| detail.contains(word));
    let place = place.or(said.then_some("the project"))?;
    let saved = match saved {
        // It has said itself what is where.
        _ if detail.contains("is in the journal") => "",
        Saved::Nothing => " Nothing was saved.",
        Saved::Unknown => {
            " Whether this change was saved is not certain: look with `fid journal list-entries` before you send it again."
        }
    };
    Some(format!("{detail}. The disk with {place} is full: make room on it, then send the command again.{saved}"))
}

/// `error`, with that advice if the disk is full.
pub(crate) fn of_call(error: ApiError, places: &[(String, &Path)], runs: bool) -> ApiError {
    if error.code() != "internal" {
        return error;
    }
    let unknown = runs || error.reason() == "journal_unavailable";
    let saved = if unknown { Saved::Unknown } else { Saved::Nothing };
    let Some(detail) = advice(error.detail(), places, saved) else { return error };
    ApiError::new(error.code(), error.reason(), &detail, error.stage()).unwrap_or(error)
}

/// `error` of opening a project, with that advice if the disk is full. Nothing has run then.
pub(crate) fn of_opening(error: HostError, places: &[(String, &Path)]) -> HostError {
    match error {
        HostError::Bus(e) => HostError::Bus(of_call(e, places, false)),
        HostError::Store { code, detail, holder: None, advice: None } if code != "not_a_project" => {
            let detail = advice(&detail, places, Saved::Nothing).unwrap_or(detail);
            HostError::Store { code, detail, holder: None, advice: None }
        }
        HostError::Internal(detail) => HostError::Internal(advice(&detail, places, Saved::Nothing).unwrap_or(detail)),
        other => other,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use fid_bus_api::ApiStage;

    #[test]
    fn a_full_disk_is_named_and_what_was_saved() {
        let error = |reason: &str, detail: &str| ApiError::new("internal", reason, detail, ApiStage::Handler).unwrap();
        let of = |reason: &str, detail: &str| of_call(error(reason, detail), &[], false).detail().to_owned();
        let full = of("storage", "file-system error: StorageFull");
        assert!(full.ends_with("make room on it, then send the command again. Nothing was saved."), "{full}");
        let unknown = of("journal_unavailable", "append_failed: database or disk is full");
        assert!(unknown.contains("make room") && unknown.contains("not certain"), "{unknown}");
        assert_eq!(of("storage", "sqlite: disk I/O error"), "sqlite: disk I/O error");
        // Three things that the journal can know: it has said the first two itself, and of the third says nothing.
        for told in ["this step was not saved. Make room", "it is not certain whether this step was saved. Make room"] {
            let detail = format!("{told} (commit: database or disk is full)");
            assert_eq!(of("journal_unavailable", &detail), detail);
        }
        let silent = of("journal_unavailable", "commit: database or disk is full");
        assert_eq!(silent.matches("certain").count(), 1, "{silent}");
        // This disk has room.
        let places = [("the project".to_owned(), Path::new("/"))];
        let error = error("storage", "sqlite: disk I/O error");
        assert_eq!(of_call(error.clone(), &places, false), error);
    }
}
