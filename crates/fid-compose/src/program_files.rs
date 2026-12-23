//! The files that the program commands and the uncertainty commands read, so that each reading is in the entry of its command (D-076, 4).
//!
//! Where a handle leads is recorded as numbers and never as a path, which can hold a user name. A copy of a
//! file is kept once the command has accepted it: one that refuses its file leaves no copy.

use crate::observe::{self, FILE_DIGEST, FILE_PLACE, FILE_SIZE};
use fid_bus::error::BusError;
use fid_canon::{digest_bytes, CValue};
use fid_store::cas::{BlobStore, CHUNK_SIZE};
use fid_types::Digest;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What a running command keeps for its files until it is done.
#[derive(Default)]
struct Desk {
    /// Whether the command can commit, so that its files are kept.
    keeps: bool,
    /// The number of each part of a path that came up, with all parts before it.
    parts: BTreeMap<PathBuf, usize>,
    copies: Vec<(Arc<[u8]>, fid_canon::Digest, BlobStore)>,
}

thread_local! {
    static DESK: RefCell<Option<Desk>> = const { RefCell::new(None) };
}

fn swap(desk: Option<Desk>) -> Option<Desk> {
    DESK.with(|d| d.try_borrow_mut().ok().and_then(|mut d| std::mem::replace(&mut *d, desk)))
}

/// The desk of one command. Dropping it puts back that of the command around it.
pub(crate) struct Open(Option<Desk>);

impl Open {
    pub(crate) fn new(keeps: bool) -> Open {
        Open(swap(Some(Desk { keeps, ..Desk::default() })))
    }

    /// Keeps the files of a command that has accepted them.
    pub(crate) fn keep(self) -> Result<(), BusError> {
        let desk = DESK.with(|d| d.try_borrow_mut().ok().and_then(|mut d| d.take()));
        for (bytes, digest, store) in desk.map(|d| d.copies).unwrap_or_default() {
            observe::put_copy(&bytes, digest, &store)?;
        }
        Ok(())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        swap(self.0.take());
    }
}

/// The numbers of `path`, as the entry has them.
fn numbered(parts: &mut BTreeMap<PathBuf, usize>, path: &Path) -> String {
    let mut out = Vec::new();
    let all: Vec<&Path> = path.ancestors().collect();
    for part in all.into_iter().rev() {
        let next = parts.len().saturating_add(1);
        out.push(parts.entry(part.to_owned()).or_insert(next).to_string());
    }
    out.join("/")
}

/// A path that leads where the recorded one led, compared with the others of its command.
fn path_of(recorded: &CValue) -> Option<Option<PathBuf>> {
    match recorded {
        CValue::Null => Some(None),
        CValue::Str(text) if !text.is_empty() && text.split('/').all(|n| n.parse::<usize>().is_ok()) => {
            Some(Some(Path::new("/").join(text)))
        }
        _ => None,
    }
}

/// Where a handle leads: `find`, or in a replay what stands for it.
pub(crate) fn place(find: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    match observe::recorded_value(FILE_PLACE, path_of) {
        // After a reading that does not fit, the replay has its verdict whatever comes of this.
        Some(recorded) => recorded.ok().flatten(),
        None => {
            let found = find();
            let numbers = |desk: &mut Desk| found.as_deref().map(|path| numbered(&mut desk.parts, path));
            let value = DESK.with(|d| d.try_borrow_mut().ok().and_then(|mut d| d.as_mut().map(numbers)));
            // Without a command, or without the numbers, nothing is recorded, which the entry says.
            match value {
                Some(numbers) => observe::note_value(FILE_PLACE, numbers.map_or(CValue::Null, CValue::Str)),
                None => observe::lacks(FILE_PLACE),
            }
            found
        }
    }
}

/// The digest of a file: `take`, or in a replay the recorded one; `unread` where that says that the file could not
/// be read, or where the reading does not fit, which gives the replay its verdict.
pub(crate) fn digest<E>(take: impl FnOnce() -> Result<Digest, E>, unread: impl FnOnce() -> E) -> Result<Digest, E> {
    let parse = |v: &CValue| match v {
        CValue::Null => Some(None),
        CValue::Str(text) => Digest::parse(text).ok().map(Some),
        _ => None,
    };
    if let Some(recorded) = observe::recorded_value(FILE_DIGEST, parse) {
        return recorded.ok().flatten().ok_or_else(unread);
    }
    let found = take();
    let text = found.as_ref().map_or(CValue::Null, |d| CValue::Str(d.as_str().to_owned()));
    observe::note_value(FILE_DIGEST, text);
    found
}

/// The bytes of an input file: those of `take`, of which `store` gets a copy once the command has accepted
/// them, or in a replay the recorded ones.
pub(crate) fn bytes(
    store: impl FnOnce() -> Result<BlobStore, BusError>,
    take: impl FnOnce() -> Result<Vec<u8>, BusError>,
) -> Result<Vec<u8>, BusError> {
    if !observe::in_call() {
        return take();
    }
    if let Some(bytes) = observe::replay_file()? {
        observe::observe_file(digest_bytes(&bytes), true)?;
        return Ok(bytes.to_vec());
    }
    let bytes = take()?;
    if bytes.len() as u64 > CHUNK_SIZE {
        observe::lacks(FILE_SIZE);
        return Ok(bytes);
    }
    let digest = digest_bytes(&bytes);
    let keeps = DESK.with(|d| d.try_borrow().is_ok_and(|d| d.as_ref().is_some_and(|d| d.keeps)));
    if keeps {
        let copy = (Arc::from(bytes.as_slice()), digest, store()?);
        observe::note_content(&copy.0)?;
        DESK.with(|d| {
            if let Some(desk) = d.try_borrow_mut().ok().as_deref_mut().and_then(Option::as_mut) {
                desk.copies.push(copy);
            }
        });
    }
    observe::observe_file(digest, keeps)?;
    Ok(bytes)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// What the commands ask of two places has the same answer for what a replay gets.
    #[test]
    fn numbers_answer_like_the_paths() {
        let paths = ["/home/someone/work/a.csv", "/home/someone/work", "/home/someone/in/a.csv", "/home/someone", "/"];
        let paths = paths.map(PathBuf::from);
        let mut parts = BTreeMap::new();
        let texts: Vec<String> = paths.iter().chain(&paths).map(|p| numbered(&mut parts, p)).collect();
        assert_eq!(texts[0], "1/2/3/4/5");
        assert_eq!(texts[..5], texts[5..]);
        let stand: Vec<PathBuf> = texts.iter().map(|t| path_of(&CValue::Str(t.clone())).unwrap().unwrap()).collect();
        for (a, x) in paths.iter().zip(&stand) {
            for (b, y) in paths.iter().zip(&stand) {
                assert_eq!(a == b, x == y, "{a:?} {b:?}");
                assert_eq!(a.parent() == Some(b), x.parent() == Some(y), "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn only_numbers_are_a_place() {
        assert_eq!(path_of(&CValue::Null), Some(None));
        for bad in ["", "..", "1/../2", "/1", "1//2", "a"] {
            assert_eq!(path_of(&CValue::Str(bad.to_owned())), None, "{bad:?}");
        }
        assert_eq!(path_of(&CValue::Num(1.0)), None);
    }
}
