//! Which scan a person has put in the place of another one, kept on this computer until the window opens the project
//! again (REQ-VIZ.SHELL.DOCK.WINDOW-036). It is a way to look and no part of the project, so that it can be kept of
//! one that is open only for reading, and nobody else gets it. Best effort: without the file the window shows what it
//! would show by itself.
use fid_compose::DisplayFrame;
use fid_uuid::Uuid;
use std::path::{Path, PathBuf};

/// Far more than a person puts in front one by one.
const MOST: usize = 256;

/// The file of one project.
#[derive(Debug, Clone)]
pub(crate) struct Kept {
    file: PathBuf,
    /// What it holds, as far as this window knows.
    held: Option<String>,
}

/// The last fit and the last comparison: with another one the choice was made for another picture.
fn state(frame: &DisplayFrame) -> String {
    let fit = frame.fits.iter().max_by_key(|f| f.at).map(|f| f.id);
    let field = frame.fields.iter().max_by_key(|f| f.at).map(|f| f.field);
    let id = |id: Option<Uuid>| id.map_or_else(|| "-".into(), |id| id.to_string());
    format!("{} {}", id(fit), id(field))
}

fn text(frame: &DisplayFrame, first: &[Uuid]) -> String {
    let ids = first.iter().take(MOST).map(|id| format!("{id}\n"));
    std::iter::once(format!("{}\n", state(frame))).chain(ids).collect()
}

impl Kept {
    pub(crate) fn of(folder: &Path, project: Uuid) -> Self {
        Self { file: folder.join(format!("{project}.txt")), held: None }
    }

    /// The file beside it that is there while the realistic look is chosen.
    fn look(&self) -> PathBuf {
        self.file.with_extension("realistic")
    }
    pub(crate) fn has_look(&self) -> bool {
        self.look().is_file()
    }
    pub(crate) fn keep_look(&self, on: bool) {
        let file = self.look();
        let _ = match (on, file.parent()) {
            (true, Some(folder)) => std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&file, "")),
            _ => std::fs::remove_file(&file),
        };
    }

    /// What was put in front when the project was open last, if nothing was fitted or compared since.
    pub(crate) fn read(&mut self, frame: &DisplayFrame) -> Vec<Uuid> {
        let is_small = std::fs::symlink_metadata(&self.file).is_ok_and(|m| m.is_file() && m.len() < 64 * 1024);
        let Some(held) = is_small.then(|| std::fs::read_to_string(&self.file).ok()).flatten() else {
            return Vec::new();
        };
        let mut lines = held.lines();
        let is_same = lines.next() == Some(state(frame).as_str());
        let ids = lines.filter(|_| is_same).filter_map(|l| Uuid::parse(l).ok()).take(MOST).collect();
        self.held = Some(held);
        ids
    }

    /// Keeps what is in front now. With nothing there the file goes.
    pub(crate) fn write(&mut self, frame: &DisplayFrame, first: &[Uuid]) {
        let now = (!first.is_empty()).then(|| text(frame, first));
        if now == self.held {
            return;
        }
        let _ = match &now {
            Some(text) => self.replace(text),
            None => std::fs::remove_file(&self.file),
        };
        self.held = now;
    }

    /// A new file and then a rename, so that the old one is never half written.
    fn replace(&self, text: &str) -> std::io::Result<()> {
        if let Some(folder) = self.file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let new = self.file.with_extension(format!("{}.tmp", std::process::id()));
        let done = std::fs::write(&new, text).and_then(|()| std::fs::rename(&new, &self.file));
        if done.is_err() {
            let _ = std::fs::remove_file(&new);
        }
        done
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_look_is_kept_for_one_project() {
        let folder = std::env::temp_dir().join(format!("fid-desktop-kept-{}", std::process::id()));
        let of = |n: u128| Kept::of(&folder, Uuid::from_u128(n));
        assert!(!of(1).has_look());
        of(1).keep_look(true);
        assert!(of(1).has_look() && !of(2).has_look());
        of(1).keep_look(false);
        of(1).keep_look(false);
        assert!(!of(1).has_look());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
