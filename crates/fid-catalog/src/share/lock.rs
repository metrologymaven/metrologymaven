//! RPT.CATALOG.SHARE.LOCK. Current points at a digest-named immutable snapshot.
//! Renaming a small manifest is the single publication point. Readers that
//! already hold a snapshot stay on the previous generation.
use crate::{Catalog, Mode};
use fid_types::Digest;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
static COUNT: AtomicU64 = AtomicU64::new(0);
fn nonce() -> String {
    format!(
        "{}-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    )
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Holder {
    pub owner: String,
    pub host: String,
    pub process: u32,
    pub expires: u64,
    token: String,
}
#[derive(Debug)]
pub enum LockError {
    Locked(Holder),
    Unsafe,
    SnapshotDigestMismatch,
}
impl From<io::Error> for LockError {
    fn from(_: io::Error) -> Self {
        Self::Unsafe
    }
}
impl LockError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Locked(_) => "stats.share_locked",
            Self::Unsafe => "stats.share_unsafe",
            Self::SnapshotDigestMismatch => "stats.snapshot_digest_mismatch",
        }
    }
}
pub struct WriterLock {
    dir: PathBuf,
    holder: Holder,
    file: File,
}
fn now() -> Result<u64, LockError> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| LockError::Unsafe)?.as_secs())
}
fn read_holder(path: &Path) -> Result<Holder, LockError> {
    let file = File::open(path)?;
    if file.metadata()?.len() > 4096 {
        return Err(LockError::Unsafe);
    }
    serde_json::from_reader(file.take(4096)).map_err(|_| LockError::Unsafe)
}
fn regular(path: &Path) -> Result<(), LockError> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(LockError::Unsafe);
    }
    Ok(())
}
impl WriterLock {
    pub fn acquire(dir: &Path, owner: &str) -> Result<Self, LockError> {
        let host =
            std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "local".into());
        Self::acquire_at(dir, owner, &host, now()?, 300)
    }
    fn acquire_at(dir: &Path, owner: &str, host: &str, at: u64, ttl: u64) -> Result<Self, LockError> {
        if owner.is_empty()
            || owner.len() > 256
            || host.len() > 256
            || owner.chars().chain(host.chars()).any(char::is_control)
        {
            return Err(LockError::Unsafe);
        }
        let dir = fs::canonicalize(dir)?;
        let path = dir.join(".writer");
        let holder = Holder {
            owner: owner.into(),
            host: host.into(),
            process: std::process::id(),
            expires: at.saturating_add(ttl),
            token: nonce(),
        };
        let data = serde_json::to_vec(&holder).map_err(|_| LockError::Unsafe)?;
        // On Windows an OS lock prevents even the owner from reading via a
        // second handle. Keep the exclusive lease readable and lock a stable guard.
        let guard_path = dir.join(".writer-guard");
        let guard = match File::create_new(&guard_path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                regular(&guard_path)?;
                OpenOptions::new().read(true).write(true).open(&guard_path)?
            }
            Err(e) => return Err(e.into()),
        };
        if guard.try_lock().is_err() {
            return Err(LockError::Locked(read_holder(&path)?));
        }
        let mut file = match File::create_new(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                regular(&path)?;
                let old = read_holder(&path)?;
                if old.owner != owner || old.expires > at {
                    return Err(LockError::Locked(old));
                }
                fs::remove_file(&path)?;
                File::create_new(&path)?
            }
            Err(e) => return Err(e.into()),
        };
        file.write_all(&data)?;
        file.sync_all()?;
        if read_holder(&path)? != holder {
            return Err(LockError::Unsafe);
        }
        Ok(Self { dir, holder, file: guard })
    }
    pub fn holder(&self) -> &Holder {
        &self.holder
    }
    pub fn publish_snapshot(&self, catalog: &Catalog) -> Result<Digest, LockError> {
        if read_holder(&self.dir.join(".writer"))? != self.holder {
            return Err(LockError::Unsafe);
        }
        let temp = self.dir.join(format!(".snapshot-{}", nonce()));
        let target = temp.to_str().ok_or(LockError::Unsafe)?;
        // A consistent image includes committed WAL pages without writing the source.
        catalog.connection().execute("VACUUM INTO ?", [target]).map_err(|_| LockError::Unsafe)?;
        let temp = Temp(temp);
        OpenOptions::new().write(true).open(&temp.0)?.sync_all()?;
        let digest = file_digest(&temp.0)?;
        let final_path = snapshot_path(&self.dir, digest);
        if final_path.exists() {
            if file_digest(&final_path)? != digest {
                return Err(LockError::SnapshotDigestMismatch);
            }
        } else {
            fs::rename(&temp.0, final_path)?
        }
        let pointer = Temp(self.dir.join(format!(".current-{}", nonce())));
        let mut f = File::create_new(&pointer.0)?;
        f.write_all(digest.as_str().as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&pointer.0, self.dir.join("current"))?;
        Ok(digest)
    }
    pub fn finish(self, catalog: &Catalog) -> Result<Digest, LockError> {
        self.publish_snapshot(catalog)
    }
}
impl Drop for WriterLock {
    fn drop(&mut self) {
        let p = self.dir.join(".writer");
        if read_holder(&p).is_ok_and(|h| h == self.holder) {
            let _ = fs::remove_file(p);
        }
        let _ = self.file.unlock();
    }
}
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn file_digest(path: &Path) -> Result<Digest, LockError> {
    regular(path)?;
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut b = [0; 65536];
    loop {
        let n = f.read(&mut b)?;
        if n == 0 {
            break;
        }
        h.update(&b[..n])
    }
    Ok(Digest::from_bytes(h.finalize().into()))
}
fn snapshot_path(dir: &Path, digest: Digest) -> PathBuf {
    dir.join(format!("{}.sqlite", digest.hex()))
}
pub fn open_snapshot(dir: &Path) -> Result<Catalog, LockError> {
    let path = dir.join("current");
    regular(&path)?;
    let mut s = String::new();
    File::open(path)?.take(72).read_to_string(&mut s)?;
    let digest = Digest::parse(&s).map_err(|_| LockError::SnapshotDigestMismatch)?;
    let db = snapshot_path(dir, digest);
    if file_digest(&db)? != digest {
        return Err(LockError::SnapshotDigestMismatch);
    }
    let c = Catalog::open(&db, Mode::ReadOnly).map_err(|_| LockError::Unsafe)?;
    if file_digest(&db)? != digest {
        return Err(LockError::SnapshotDigestMismatch);
    }
    Ok(c)
}
#[derive(Debug, PartialEq, Eq)]
pub enum ShareSafety {
    Safe,
    SnapshotOnly,
    Unsafe,
}
fn classify(exclusive: bool, rename: bool, byte_locks: bool) -> ShareSafety {
    if !exclusive || !rename {
        ShareSafety::Unsafe
    } else if !byte_locks {
        ShareSafety::SnapshotOnly
    } else {
        ShareSafety::Safe
    }
}
pub fn probe(dir: &Path) -> ShareSafety {
    try_probe(dir).unwrap_or(ShareSafety::Unsafe)
}
fn try_probe(dir: &Path) -> io::Result<ShareSafety> {
    let a = dir.join(format!("probe-{}", nonce()));
    let mut f = File::create_new(&a)?;
    let a = Temp(a);
    f.write_all(b"old")?;
    drop(f);
    let exclusive = File::create_new(&a.0).is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists);
    let b = dir.join(format!("probe-{}", nonce()));
    let mut f = File::create_new(&b)?;
    let b = Temp(b);
    f.write_all(b"next")?;
    drop(f);
    let old = File::open(&a.0)?;
    fs::rename(&b.0, &a.0)?;
    let mut prev = Vec::new();
    old.take(5).read_to_end(&mut prev)?;
    let renamed = prev == b"old" && fs::read(&a.0)? == b"next";
    // SQLite obtains byte-range locks through its platform VFS. A second
    // connection must conflict until the transaction releases the reservation.
    let db = dir.join(format!("probe-{}", nonce()));
    File::create_new(&db)?;
    let db = Temp(db);
    let locks = || -> rusqlite::Result<bool> {
        let one = rusqlite::Connection::open(&db.0)?;
        let two = rusqlite::Connection::open(&db.0)?;
        two.busy_timeout(Duration::ZERO)?;
        one.execute_batch("BEGIN IMMEDIATE")?;
        let blocked = two
            .execute_batch("BEGIN IMMEDIATE")
            .is_err_and(|e| e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy));
        one.execute_batch("ROLLBACK")?;
        Ok(blocked && two.execute_batch("BEGIN IMMEDIATE;ROLLBACK").is_ok())
    };
    Ok(classify(exclusive, renamed, locks().unwrap_or(false)))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_capabilities() {
        assert_eq!(classify(false, true, true), ShareSafety::Unsafe);
        assert_eq!(classify(true, false, true), ShareSafety::Unsafe);
        assert_eq!(classify(true, true, false), ShareSafety::SnapshotOnly);
    }
}
