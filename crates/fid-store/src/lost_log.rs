//! Whether the write-ahead log of a database was lost (`CORE.STO.LAYOUT`, REQ-016).
//!
//! SQLite keeps an index of the log in `project.db-shm`: how many frames the log has, and how many of them are
//! in the database already. If the log is not there or is shorter, and the index says that frames were not yet
//! in the database, then the last commits are gone: somebody removed the log, or copied the folder without it.
//! The database itself is sound, and once SQLite has opened it, it makes a new index and nothing tells of the
//! loss any more. So this is looked at before.

use std::io::Read as _;
use std::path::Path;

/// The header of the index, twice, and how much of the log is in the database.
const INDEX_BYTES: usize = 100;
/// The header of a log and that of each of its frames.
const LOG_HEADER: u64 = 32;
const FRAME_HEADER: u64 = 24;

/// What the index says: the frames of the log, those that are in the database, and the size of a page.
/// `None` for one that nobody has filled, or that another process is writing.
fn index(path: &Path) -> Option<(u32, u32, u64)> {
    let mut bytes = [0u8; INDEX_BYTES];
    std::fs::File::open(path).ok()?.read_exact(&mut bytes).ok()?;
    let word = |at: usize| Some(u32::from_ne_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    if bytes.get(..48) != bytes.get(48..96) || bytes.get(12) == Some(&0) {
        return None;
    }
    let page = match u16::from_ne_bytes(bytes.get(14..16)?.try_into().ok()?) {
        1 => 65_536,
        n => u64::from(n),
    };
    Some((word(16)?, word(96)?, page))
}

/// Whether the database `db` lacks commits that were in its log. Only what is certain counts; no file and no
/// index is `false`.
pub(crate) fn is_lost(db: &Path) -> bool {
    let beside = |end: &str| {
        let mut name = db.as_os_str().to_owned();
        name.push(end);
        std::path::PathBuf::from(name)
    };
    let (shm, wal) = (beside("-shm"), beside("-wal"));
    let look = || {
        let (frames, done, page) = index(&shm).filter(|(frames, done, _)| frames > done)?;
        let has = std::fs::symlink_metadata(&wal).map_or(0, |m| m.len());
        let needs = LOG_HEADER.saturating_add(u64::from(frames).saturating_mul(FRAME_HEADER.saturating_add(page)));
        (has < needs).then_some((frames, done))
    };
    // A program that closes the project meanwhile first says in the index that all is in the database.
    look().is_some_and(|first| look() == Some(first))
}
