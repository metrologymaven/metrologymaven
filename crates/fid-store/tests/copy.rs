//! Spec node CORE.STO.LAYOUT, REQ-011 to REQ-013 and AC-8 to AC-10: projects opened from
//! verified folders, the read-only open, and the atomic project copy (`Store::copy_to`).
//!
//! AC-9 kills a child process (this test binary, re-run with `FID_COPY_CHILD_*` set) at 50
//! copy steps chosen with seed 11 by `std::process::abort` from the copy hook, instead of the
//! timed kills of `fid-crash`; every step boundary of the copy is reachable that way.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_store::layout::{set_copy_fault, set_copy_hook, CopyStep, COPY_PREFIX, DB_FILE};
use fid_store::{CopyTarget, FolderId, OpenMode, Store, StoreError, StoreWarning, TxnError, Value, VerifiedFolder};
use fid_types::Digest;
use sha2::{Digest as _, Sha256};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

// ------------------------------------------------------------------ helpers

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        static N: AtomicU32 = AtomicU32::new(0);
        let name = format!("fid-copy-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst));
        let p = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(name);
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Target {
    parent: PathBuf,
    id: FolderId,
    name: String,
}

impl Target {
    fn new(parent: &Path, name: &str) -> Target {
        Target { parent: parent.to_path_buf(), id: FolderId::of_path(parent).unwrap(), name: name.into() }
    }
}

impl CopyTarget for Target {
    fn parent_path(&self) -> &Path {
        &self.parent
    }
    fn parent_id(&self) -> FolderId {
        self.id
    }
    fn target_name(&self) -> &str {
        &self.name
    }
}

struct Folder {
    path: PathBuf,
    id: FolderId,
    read_only: bool,
}

impl VerifiedFolder for Folder {
    fn folder_path(&self) -> &Path {
        &self.path
    }
    fn folder_id(&self) -> FolderId {
        self.id
    }
    fn read_only(&self) -> bool {
        self.read_only
    }
}

fn digest_of(text: &str) -> String {
    let hex: String = Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

/// Pseudo-random bytes (xorshift, fixed seed per call).
fn bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut s = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..len)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 24) as u8
        })
        .collect()
}

/// Commits entry `i` referencing the given blob contents.
fn commit_entry(store: &Store, i: u64, blobs: &[Vec<u8>]) {
    let h = digest_of(&format!("entry-{i}"));
    let mut txn = store.transaction();
    let mut refs = Vec::new();
    for b in blobs {
        refs.push(txn.put_blob(b.clone()).unwrap().digest());
    }
    txn.insert(
        "entries",
        &[
            ("hash", Value::from(h.as_str())),
            ("stream", Value::from("record")),
            ("branch", Value::from("main")),
            ("kind", Value::from("command")),
            ("header", Value::Blob(format!("header {i}").into_bytes())),
        ],
    );
    for (n, d) in refs.iter().enumerate() {
        txn.insert(
            "entry_blobs",
            &[
                ("entry_hash", Value::from(h.as_str())),
                ("role", Value::from(format!("r{n}").as_str())),
                ("digest", Value::from(*d)),
            ],
        );
    }
    txn.commit().unwrap();
}

/// A project with `entries` entries and `blobs` small blobs, plus `chunked` objects larger
/// than one chunk.
fn source(dir: &Path, entries: u64, blobs: u64, chunked: u64) -> Store {
    let store = Store::create(&dir.join("src")).unwrap();
    let mut k = 0;
    for i in 0..entries {
        let mut contents = Vec::new();
        while k < blobs && contents.len() < 3 {
            contents.push(bytes(k + 1, 100 + k as usize));
            k += 1;
        }
        if i < chunked {
            contents.push(bytes(1000 + i, 8 * 1024 * 1024 + 100));
        }
        commit_entry(&store, i, &contents);
    }
    while k < blobs {
        commit_entry(&store, 10_000 + k, &[bytes(k + 1, 100 + k as usize)]);
        k += 1;
    }
    store
}

fn entries(store: &Store) -> Vec<(i64, String)> {
    store
        .read(|c| {
            let mut st = c.prepare("SELECT seq, hash FROM entries ORDER BY seq")?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
        .unwrap()
}

fn referenced(store: &Store) -> Vec<String> {
    store
        .read(|c| {
            let mut st = c.prepare("SELECT DISTINCT digest FROM entry_blobs ORDER BY 1")?;
            let rows = st.query_map([], |r| r.get(0))?;
            rows.collect()
        })
        .unwrap()
}

fn temps(parent: &Path) -> Vec<String> {
    std::fs::read_dir(parent)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(COPY_PREFIX))
        .collect()
}

fn plain_publish(rename: &dyn Fn() -> Result<(), StoreError>) -> Result<(), TxnError> {
    rename().map_err(TxnError::from)
}

fn code(e: &TxnError) -> &'static str {
    e.code()
}

/// Checks a published copy: integrity, a prefix of the source's entries, every object sound.
fn check_copy(copy: &Store, source_entries: &[(i64, String)]) {
    let ok: String = copy.read(|c| c.query_row("PRAGMA integrity_check", [], |r| r.get(0))).unwrap();
    assert_eq!(ok, "ok");
    let got = entries(copy);
    assert!(!got.is_empty());
    assert_eq!(got.as_slice(), &source_entries[..got.len()], "the copy is not a prefix of the source");
    for d in referenced(copy) {
        let d = Digest::parse(&d).unwrap();
        copy.blobs().read_object(&d, 64 * 1024 * 1024).unwrap();
    }
}

// ------------------------------------------------------------------ AC-8

/// AC-8: a project with 20 entities and 50 blobs (two chunked) copied while another thread
/// keeps committing gives a sound, prefix-consistent copy with its own store-instance UUID.
#[test]
fn ac8_copy_while_committing() {
    let t = TempDir::new("ac8");
    let store = source(&t.0, 20, 50, 2);
    let out = t.0.join("out");
    std::fs::create_dir(&out).unwrap();
    let stop = AtomicBool::new(false);
    let copy = std::thread::scope(|s| {
        s.spawn(|| {
            let mut i = 0;
            while !stop.load(Ordering::SeqCst) && i < 200 {
                commit_entry(&store, 50_000 + i, &[bytes(90_000 + i, 64)]);
                i += 1;
            }
        });
        let copy = store.copy_to(&Target::new(&out, "p_copy"), |_| Ok(()), plain_publish);
        stop.store(true, Ordering::SeqCst);
        copy
    })
    .unwrap();
    check_copy(&copy, &entries(&store));
    assert_ne!(copy.location().uuid(), store.location().uuid());
    assert_eq!(copy.location().root(), out.join("p_copy"));
    assert!(temps(&out).is_empty());
    // Both chunked objects arrived with their chunks.
    let chunked = referenced(&copy)
        .into_iter()
        .filter(|d| {
            copy.blobs().read_object(&Digest::parse(d).unwrap(), 64 * 1024 * 1024).unwrap().len() > 8 * 1024 * 1024
        })
        .count();
    assert_eq!(chunked, 2);
}

// ------------------------------------------------------------------ AC-9

const CHILD_SRC: &str = "FID_COPY_CHILD_SRC";
const CHILD_OUT: &str = "FID_COPY_CHILD_OUT";
const CHILD_AT: &str = "FID_COPY_CHILD_AT";
const ABORT_MARKER: &str = "ABORT_AT";

/// The child of AC-9: copies the source and aborts at step number `FID_COPY_CHILD_AT`. Does
/// nothing when the variables are not set.
#[test]
fn copy_child() {
    let (Some(src), Some(out), Some(at)) =
        (std::env::var_os(CHILD_SRC), std::env::var_os(CHILD_OUT), std::env::var(CHILD_AT).ok())
    else {
        return;
    };
    let at: u32 = at.parse().unwrap();
    let store = Store::open(Path::new(&src), OpenMode::Write).unwrap();
    let n = Rc::new(RefCell::new(0u32));
    let seen = n.clone();
    set_copy_hook(Some(Box::new(move |s| {
        *seen.borrow_mut() += 1;
        if *seen.borrow() == at {
            // The parent checks this marker, so a child that fails earlier (a panic, a failed
            // open) does not pass for one killed at this step.
            eprintln!("{ABORT_MARKER} {at} {s:?}");
            std::process::abort();
        }
    })));
    let _ = store.copy_to(&Target::new(Path::new(&out), "p_copy"), |_| Ok(()), plain_publish);
}

fn open_retry(root: &Path) -> Store {
    let start = Instant::now();
    loop {
        match Store::open(root, OpenMode::Write) {
            Ok(s) => return s,
            Err(TxnError::Store(StoreError::Locked(_))) if start.elapsed() < Duration::from_secs(10) => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => panic!("open failed: {e}"),
        }
    }
}

/// AC-9: a copy killed at 50 steps (seed 11) never leaves a partial project at the target; the
/// next copy removes the dead temporary folder, and the source is unchanged.
#[test]
fn ac9_crash_mid_copy_leaves_no_partial_project() {
    let t = TempDir::new("ac9");
    let src_root = t.0.join("src");
    let before = {
        let store = source(&t.0, 6, 12, 0);
        entries(&store)
    };
    // Dry run: how many steps a copy reports.
    let total = {
        let store = open_retry(&src_root);
        let dry = t.0.join("dry");
        std::fs::create_dir(&dry).unwrap();
        let n = Rc::new(RefCell::new(0u32));
        let seen = n.clone();
        set_copy_hook(Some(Box::new(move |_| *seen.borrow_mut() += 1)));
        store.copy_to(&Target::new(&dry, "p_copy"), |_| Ok(()), plain_publish).unwrap();
        set_copy_hook(None);
        let total = *n.borrow();
        total
    };
    assert!(total >= 10, "{total} steps");
    let mut s: u64 = 11;
    let exe = std::env::current_exe().unwrap();
    for run in 0..50 {
        s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let at = 1 + ((s >> 33) % u64::from(total)) as u32;
        let out = t.0.join(format!("out{run}"));
        std::fs::create_dir(&out).unwrap();
        let child = Command::new(&exe)
            .args(["--exact", "copy_child", "--nocapture", "--test-threads=1"])
            .env(CHILD_SRC, &src_root)
            .env(CHILD_OUT, &out)
            .env(CHILD_AT, at.to_string())
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&child.stderr);
        assert!(
            !child.status.success() && stderr.contains(&format!("{ABORT_MARKER} {at} ")),
            "run {run}: the child was not killed at step {at}: {}\n{stderr}",
            child.status
        );
        let target = out.join("p_copy");
        let store = open_retry(&src_root);
        if target.exists() {
            // Only a completed rename publishes: the copy is whole.
            let copy = open_retry(&target);
            check_copy(&copy, &before);
        }
        // The next copy into the same parent removes the dead temporary folder.
        drop(store.copy_to(&Target::new(&out, "again"), |_| Ok(()), plain_publish).unwrap());
        assert!(temps(&out).is_empty(), "run {run} (step {at}): {:?}", temps(&out));
        assert_eq!(entries(&store), before, "run {run}: the source changed");
    }
}

// ------------------------------------------------------------------ AC-10 and REQ-011

/// AC-10: an existing target, or a blob that no longer matches its name, fails the copy;
/// nothing appears at the target and no temporary folder remains.
#[test]
fn ac10_existing_target_and_corrupt_blob() {
    let t = TempDir::new("ac10");
    let store = source(&t.0, 3, 6, 0);
    let out = t.0.join("out");
    std::fs::create_dir_all(out.join("taken")).unwrap();
    let e = store.copy_to(&Target::new(&out, "taken"), |_| Ok(()), plain_publish).unwrap_err();
    assert_eq!(code(&e), "not_empty");
    assert!(temps(&out).is_empty());

    let victim = Digest::parse(&referenced(&store)[0]).unwrap();
    let path = store.blobs().path_of(&victim);
    let mut perm = std::fs::metadata(&path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    std::fs::set_permissions(&path, perm).unwrap();
    std::fs::write(&path, b"tampered").unwrap();
    let e = store.copy_to(&Target::new(&out, "p_copy"), |_| Ok(()), plain_publish).unwrap_err();
    assert_eq!(code(&e), "blob_corrupt");
    assert!(!out.join("p_copy").exists());
    assert!(temps(&out).is_empty());
}

/// REQ-012 on every platform (Windows included): a non-empty folder that appears at the target
/// after the check is never replaced; the rename fails and the temporary folder is removed.
#[test]
fn nonempty_target_appearing_before_rename_is_refused() {
    let t = TempDir::new("race");
    let store = source(&t.0, 2, 3, 0);
    let out = t.0.join("out");
    std::fs::create_dir(&out).unwrap();
    let target = out.join("p_copy");
    let planted = target.clone();
    set_copy_hook(Some(Box::new(move |s| {
        if s == CopyStep::BeforeRename {
            std::fs::create_dir(&planted).unwrap();
            std::fs::write(planted.join("keep.txt"), b"mine").unwrap();
        }
    })));
    let e = store.copy_to(&Target::new(&out, "p_copy"), |_| Ok(()), plain_publish).unwrap_err();
    set_copy_hook(None);
    assert_eq!(code(&e), "not_empty");
    assert_eq!(std::fs::read(target.join("keep.txt")).unwrap(), b"mine");
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 1);
    assert!(temps(&out).is_empty());
}

/// REQ-012: the post-rename identity check runs on every published copy, after the rename.
#[test]
fn post_rename_identity_check_runs() {
    let t = TempDir::new("ident");
    let store = source(&t.0, 2, 3, 0);
    let out = t.0.join("out");
    std::fs::create_dir(&out).unwrap();
    let log = Rc::new(RefCell::new(Vec::new()));
    let sink = log.clone();
    set_copy_hook(Some(Box::new(move |s| sink.borrow_mut().push(s))));
    let copy = store.copy_to(&Target::new(&out, "p_copy"), |_| Ok(()), plain_publish).unwrap();
    set_copy_hook(None);
    let log = log.borrow();
    let pos = |s| log.iter().position(|x| *x == s).unwrap_or_else(|| panic!("{s:?} missing: {log:?}"));
    assert!(pos(CopyStep::Closed) < pos(CopyStep::BeforeRename));
    assert!(pos(CopyStep::Renamed) < pos(CopyStep::IdentityChecked));
    assert_eq!(copy.location().folder_id().unwrap(), FolderId::of_path(&out.join("p_copy")).unwrap());
}

/// REQ-013: `publish` that refuses (no rename) or fails after the rename leaves nothing.
#[test]
fn publish_refusal_and_failure_leave_nothing() {
    let t = TempDir::new("pub");
    let store = source(&t.0, 2, 3, 0);
    let out = t.0.join("out");
    std::fs::create_dir(&out).unwrap();
    let e = store
        .copy_to(&Target::new(&out, "p_copy"), |_| Ok(()), |_rename| Err(StoreError::NotEmpty.into()))
        .unwrap_err();
    assert_eq!(code(&e), "not_empty");
    assert!(!out.join("p_copy").exists() && temps(&out).is_empty());
    let e = store
        .copy_to(
            &Target::new(&out, "p_copy"),
            |_| Ok(()),
            |rename| {
                rename().unwrap();
                Err(TxnError::Io(std::io::Error::other("source commit failed")))
            },
        )
        .unwrap_err();
    assert_eq!(code(&e), "io");
    assert!(!out.join("p_copy").exists() && temps(&out).is_empty());
    // finish runs on the copy before it is published; its error aborts the copy.
    let e = store
        .copy_to(&Target::new(&out, "p_copy"), |_| Err(TxnError::Io(std::io::Error::other("no"))), plain_publish)
        .unwrap_err();
    assert_eq!(code(&e), "io");
    assert!(!out.join("p_copy").exists() && temps(&out).is_empty());
}

/// Fails step `at`; the steps that were reached go to the returned log.
fn fail_at(at: CopyStep, with: fn() -> StoreError) -> Rc<RefCell<Vec<CopyStep>>> {
    let log = Rc::new(RefCell::new(Vec::new()));
    let sink = log.clone();
    set_copy_fault(Some(Box::new(move |s| {
        sink.borrow_mut().push(s);
        (s == at).then(with)
    })));
    log
}

fn full() -> StoreError {
    StoreError::Io(std::io::Error::from(std::io::ErrorKind::StorageFull))
}

/// REQ-013, and the same for a new project: whatever step fails, nothing is at the target and no
/// temporary folder is left, so that the same call works as soon as the cause is gone.
#[test]
fn a_failure_at_any_step_leaves_nothing() {
    use CopyStep::*;
    let t = TempDir::new("fault");
    let store = source(&t.0, 2, 3, 0);
    let before = entries(&store);
    let out = t.0.join("out");
    std::fs::create_dir(&out).unwrap();
    let of_both = [TempLocked, Opened, Finished, Closed, Synced, BeforeRename, Renamed, IdentityChecked];
    for (creates, steps) in [(true, &of_both[..]), (false, &of_both[..]), (false, &[DatabaseCopied, BlobCopied])] {
        for step in steps {
            let run = || {
                let target = Target::new(&out, "p_new");
                if creates {
                    Store::create_into(&target, |new| {
                        commit_entry(new, 1, &[b"first".to_vec()]);
                        Ok(())
                    })
                } else {
                    store.copy_into(&target, |_| Ok(()), plain_publish)
                }
            };
            let log = fail_at(*step, full);
            let e = run().unwrap_err();
            set_copy_fault(None);
            assert_eq!(code(&e), "io", "{step:?}");
            let mut ran = log.borrow().clone();
            // After the rename the folder is taken back, which is the only step that may follow.
            if matches!(step, Renamed | IdentityChecked) {
                assert_eq!(ran.pop(), Some(TakingBack));
            }
            assert_eq!(ran.last(), Some(step), "a step ran after the one that failed");
            assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0, "{step:?}");
            let made = run().unwrap().open().unwrap();
            assert_eq!(entries(&made).len(), if creates { 1 } else { before.len() }, "{step:?}");
            drop(made);
            std::fs::remove_dir_all(out.join("p_new")).unwrap();
        }
    }
    assert_eq!(entries(&store), before);
}

/// A new project does not take the place of anything, and `finish` can still refuse it.
#[test]
fn a_new_project_replaces_nothing() {
    let t = TempDir::new("new");
    let taken = t.0.join("taken");
    std::fs::create_dir(&taken).unwrap();
    let e = Store::create_into(&Target::new(&t.0, "taken"), |_| Ok(())).unwrap_err();
    assert_eq!(code(&e), "not_empty");
    // The target appears while the project is being made.
    let e = Store::create_into(&Target::new(&t.0, "late"), |_| {
        std::fs::create_dir(t.0.join("late")).unwrap();
        std::fs::write(t.0.join("late/mine"), b"x").unwrap();
        Ok(())
    });
    assert_eq!(code(&e.unwrap_err()), "not_empty");
    assert_eq!(std::fs::read(t.0.join("late/mine")).unwrap(), b"x");
    let e = Store::create_into(&Target::new(&t.0, "p"), |_| Err(TxnError::Io(std::io::Error::other("no"))));
    assert_eq!(code(&e.unwrap_err()), "io");
    assert!(!t.0.join("p").exists() && temps(&t.0).is_empty());
}

/// REQ-011: the temporary folder is made below the parent folder that was checked, and not at its path, where a link
/// is a moment later.
#[cfg(unix)]
#[test]
fn req011_the_temporary_folder_goes_into_the_checked_parent() {
    /// The parent is asked for its identity once it is held open.
    struct Swapped(Target, PathBuf, PathBuf);
    impl CopyTarget for Swapped {
        fn parent_path(&self) -> &Path {
            self.0.parent_path()
        }
        fn parent_id(&self) -> FolderId {
            std::fs::rename(&self.0.parent, &self.1).unwrap();
            std::os::unix::fs::symlink(&self.2, &self.0.parent).unwrap();
            self.0.id
        }
        fn target_name(&self) -> &str {
            self.0.target_name()
        }
    }
    let t = TempDir::new("link-once");
    let (place, aside, outside) = (t.0.join("place"), t.0.join("aside"), t.0.join("outside"));
    std::fs::create_dir(&place).unwrap();
    std::fs::create_dir(&outside).unwrap();
    let target = Swapped(Target::new(&place, "p"), aside.clone(), outside.clone());
    // The link goes away again once the temporary folder is there.
    let (from, to) = (aside, place.clone());
    set_copy_hook(Some(Box::new(move |step| {
        if step == CopyStep::TempLocked {
            assert_eq!(temps(&from).len(), 1);
            std::fs::remove_file(&to).unwrap();
            std::fs::rename(&from, &to).unwrap();
        }
    })));
    let made = Store::create_into(&target, |_| Ok(()));
    set_copy_hook(None);
    made.unwrap();
    assert!(place.join("p").join(DB_FILE).is_file());
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
}

/// REQ-011: a program that puts a link in the place of the parent folder and takes it away again, without a
/// pause, gets nothing made where the link leads.
#[cfg(target_os = "linux")]
#[test]
fn req011_nothing_is_made_behind_a_link_that_comes_and_goes() {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    const ROUNDS: usize = 5000;
    let t = TempDir::new("link-loop");
    let (place, link, outside) = (t.0.join("place"), t.0.join("link"), t.0.join("outside"));
    std::fs::create_dir(&place).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let target = |n: usize| Target { name: format!("p{n}"), ..Target::new(&place, "") };
    let targets: Vec<Target> = (0..ROUNDS).map(target).collect();
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(Ordering::SeqCst) {
                renameat_with(CWD, &place, CWD, &link, RenameFlags::EXCHANGE).unwrap();
            }
        });
        for target in &targets {
            // Most are refused, and which ones is chance.
            let _ = Store::create_into(target, |_| Ok(()));
        }
        stop.store(true, Ordering::SeqCst);
    });
    let left: Vec<_> = std::fs::read_dir(&outside).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert!(left.is_empty(), "{left:?}");
}

/// REQ-011: a folder whose identity is not the verified one is refused (`outside_root`), when
/// opened and when checked again after the database is open.
#[test]
fn req011_swapped_folder_is_refused() {
    let t = TempDir::new("swap");
    drop(Store::create(&t.0.join("a")).unwrap());
    drop(Store::create(&t.0.join("b")).unwrap());
    let a = t.0.join("a");
    let b_id = FolderId::of_path(&t.0.join("b")).unwrap();
    let wrong = Folder { path: a.clone(), id: b_id, read_only: false };
    assert_eq!(Store::open_at(&wrong, OpenMode::Write).unwrap_err().code(), "outside_root");
    let right = Folder { path: a.clone(), id: FolderId::of_path(&a).unwrap(), read_only: false };
    let store = Store::open_at(&right, OpenMode::Read).unwrap();
    // Swap: move `a` away and put `b` in its place while the store is open (Unix allows it).
    if cfg!(unix) {
        std::fs::rename(&a, t.0.join("a-moved")).unwrap();
        std::fs::rename(t.0.join("b"), &a).unwrap();
        assert_eq!(store.location().check_identity(right.id).unwrap_err().code(), "outside_root");
    }
}

/// REQ-011: a read-only folder opens with no lock and no write; a write open of it, or one
/// that would need the WAL, is refused.
#[test]
fn req011_read_only_open_writes_nothing() {
    let t = TempDir::new("ro");
    let root = t.0.join("p");
    drop(source(&t.0, 3, 4, 0));
    std::fs::rename(t.0.join("src"), &root).unwrap();
    // The listing, and every file's bytes and modification time. Folder modification times
    // are left out: NTFS updates them lazily, so a `DirEntry` can report a stale one.
    let snapshot = |p: &Path| -> Vec<(String, Vec<u8>, Option<std::time::SystemTime>)> {
        let mut out = Vec::new();
        let mut stack = vec![p.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let e = e.unwrap();
                let m = std::fs::symlink_metadata(e.path()).unwrap();
                if m.is_dir() {
                    stack.push(e.path());
                    out.push((e.path().to_string_lossy().into_owned(), Vec::new(), None));
                } else {
                    out.push((
                        e.path().to_string_lossy().into_owned(),
                        std::fs::read(e.path()).unwrap(),
                        Some(m.modified().unwrap()),
                    ));
                }
            }
        }
        out.sort();
        out
    };
    let before = snapshot(&root);
    let ro = Folder { path: root.clone(), id: FolderId::of_path(&root).unwrap(), read_only: true };
    {
        let store = Store::open_at(&ro, OpenMode::Read).unwrap();
        assert_eq!(store.mode(), OpenMode::Read);
        assert_eq!(entries(&store).len(), 3);
    }
    assert_eq!(snapshot(&root), before);
    assert_eq!(Store::open_at(&ro, OpenMode::Write).unwrap_err().code(), "invariant_violated");
    // Files with content may hold commits that the database lacks.
    for (suffix, code) in [("-wal", "read_only_unavailable"), ("-journal", "leftover_journal")] {
        let file = root.join(format!("{DB_FILE}{suffix}"));
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(Store::open_at(&ro, OpenMode::Read).unwrap_err().code(), code, "{suffix}");
        std::fs::remove_file(file).unwrap();
    }
    // A log without content holds no change.
    std::fs::write(root.join(format!("{DB_FILE}-wal")), b"").unwrap();
    assert_eq!(entries(&Store::open_at(&ro, OpenMode::Read).unwrap()).len(), 3);
    std::fs::remove_file(root.join(format!("{DB_FILE}-wal"))).unwrap();
    // An index without its log: the log was lost. A link or a folder is no log either.
    let beside = |suffix: &str| root.join(format!("{DB_FILE}{suffix}"));
    std::fs::write(beside("-shm"), b"x").unwrap();
    assert_eq!(Store::open_at(&ro, OpenMode::Read).unwrap_err().code(), "read_only_unavailable");
    std::fs::remove_file(beside("-shm")).unwrap();
    for suffix in ["-wal", "-shm", "-journal"] {
        std::fs::create_dir(beside(suffix)).unwrap();
        assert_eq!(Store::open_at(&ro, OpenMode::Read).unwrap_err().code(), "read_only_unavailable", "{suffix}");
        std::fs::remove_dir(beside(suffix)).unwrap();
        #[cfg(unix)]
        {
            let empty = root.parent().unwrap().join("empty");
            std::fs::write(&empty, b"").unwrap();
            std::os::unix::fs::symlink(&empty, beside(suffix)).unwrap();
            assert_eq!(Store::open_at(&ro, OpenMode::Read).unwrap_err().code(), "read_only_unavailable", "{suffix}");
            std::fs::remove_file(beside(suffix)).unwrap();
        }
    }
    // What a session that only reads leaves behind holds nothing.
    assert_eq!(entries(&Store::open(&root, OpenMode::Read).unwrap()).len(), 3);
    assert_eq!(std::fs::metadata(root.join(format!("{DB_FILE}-wal"))).unwrap().len(), 0);
    let before = snapshot(&root);
    assert_eq!(entries(&Store::open_at(&ro, OpenMode::Read).unwrap()).len(), 3);
    assert_eq!(snapshot(&root), before);
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let there = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_folder(&entry.path(), &there);
        } else {
            std::fs::copy(entry.path(), there).unwrap();
        }
    }
}

/// REQ-011: what ordinary use leaves in the folder does not stop a read-only open. After a crash the
/// last commits are in the log, which only a write open merges: the refusal says so, and after that
/// open the project can be read with nothing lost.
#[test]
fn req011_read_only_open_after_use_and_after_a_crash() {
    let t = TempDir::new("rouse");
    let root = t.0.join("src");
    drop(source(&t.0, 3, 4, 0));
    let reads = |root: &Path| {
        let ro = Folder { path: root.to_path_buf(), id: FolderId::of_path(root).unwrap(), read_only: true };
        Store::open_at(&ro, OpenMode::Read).map(|s| entries(&s).len())
    };
    // A reader of a project that can be written cannot remove its empty log.
    drop(Store::open(&root, OpenMode::Read).unwrap());
    let log = std::fs::metadata(root.join(format!("{DB_FILE}-wal"))).map(|m| m.len());
    assert_eq!(log.ok(), Some(0), "the case of this test: SQLite left an empty log");
    assert_eq!(reads(&root).unwrap(), 3);

    // The files as they are when a writer dies after its commit.
    let writer = Store::open(&root, OpenMode::Write).unwrap();
    commit_entry(&writer, 4, &[b"last".to_vec()]);
    let died = t.0.join("died");
    copy_folder(&root, &died);
    drop(writer);
    assert_ne!(std::fs::metadata(died.join(format!("{DB_FILE}-wal"))).unwrap().len(), 0);
    let e = reads(&died).unwrap_err();
    assert_eq!(code(&e), "read_only_unavailable");
    assert!(e.to_string().contains("not closed cleanly") && e.to_string().contains("close-project"), "{e}");
    drop(Store::open(&died, OpenMode::Write).unwrap());
    assert_eq!(reads(&died).unwrap(), 4);
}

/// REQ-011: a read-only open probes the project's `lock` without writing; a writer holding it
/// makes the open, and a copy from an `immutable` source, `read_only_unavailable`.
#[test]
fn req011_read_only_open_refuses_a_live_writer() {
    let t = TempDir::new("rolock");
    let root = t.0.join("src");
    drop(source(&t.0, 3, 4, 0));
    let ro = Folder { path: root.clone(), id: FolderId::of_path(&root).unwrap(), read_only: true };
    {
        let writer = Store::open(&root, OpenMode::Write).unwrap();
        assert_eq!(Store::open_at(&ro, OpenMode::Read).unwrap_err().code(), "read_only_unavailable");
        drop(writer);
    }
    let out = t.0.join("out");
    std::fs::create_dir(&out).unwrap();
    let snapshot = Store::open_at(&ro, OpenMode::Read).unwrap();
    // No writer: the copy from the import-root source succeeds.
    check_copy(&snapshot.copy_to(&Target::new(&out, "ok"), |_| Ok(()), plain_publish).unwrap(), &entries(&snapshot));
    // A writer appears while the snapshot is open: the copy is refused and leaves nothing.
    let writer = Store::open(&root, OpenMode::Write).unwrap();
    let e = snapshot.copy_to(&Target::new(&out, "p_copy"), |_| Ok(()), plain_publish).unwrap_err();
    assert_eq!(code(&e), "read_only_unavailable");
    assert!(!out.join("p_copy").exists() && temps(&out).is_empty());
    drop(writer);
}

/// REQ-013 with two copiers into the same parent: a second copy, whose stale cleanup runs
/// while the first is inside `publish` (its temporary folder already closed), never makes the
/// first publish a partial project. On Unix the first copy holds its lock through the rename
/// and is published; on Windows cleanup claims the unlocked folder and the first copy's rename
/// fails cleanly. Leftover temporary and claimed folders are removed by the next copy.
#[test]
fn stale_cleanup_during_publish_never_publishes_a_partial_project() {
    let t = TempDir::new("two");
    let store = source(&t.0, 4, 8, 1);
    let before = entries(&store);
    let out = t.0.join("out");
    std::fs::create_dir(&out).unwrap();
    // A dead copier's folder, unlocked and half written, and an unfinished claim.
    let dead = out.join(format!("{COPY_PREFIX}{}", "0123456789abcdef0123456789abcdef"));
    std::fs::create_dir_all(dead.join("blobs")).unwrap();
    std::fs::write(dead.join(DB_FILE), b"half").unwrap();
    let claimed = out.join(format!("{COPY_PREFIX}dead-{}", "fedcba9876543210fedcba9876543210"));
    std::fs::create_dir_all(claimed.join("tmp")).unwrap();

    let log = Rc::new(RefCell::new(Vec::new()));
    let sink = log.clone();
    set_copy_hook(Some(Box::new(move |s| sink.borrow_mut().push(s))));
    let first = store.copy_to(
        &Target::new(&out, "a"),
        |_| Ok(()),
        |rename| {
            // The second copier runs its stale cleanup now, while the first copy's temporary
            // folder is closed and waiting for its rename.
            let second = store.copy_to(&Target::new(&out, "b"), |_| Ok(()), plain_publish).unwrap();
            check_copy(&second, &before);
            rename().map_err(TxnError::from)
        },
    );
    set_copy_hook(None);
    let claims = log.borrow().iter().filter(|s| **s == CopyStep::StaleClaimed).count();
    match first {
        Ok(copy) => {
            if !cfg!(unix) {
                panic!("the first copy should have been claimed on this platform");
            }
            check_copy(&copy, &before);
            assert_eq!(claims, 1, "only the dead copier's folder is claimed");
        }
        Err(e) => {
            if cfg!(unix) {
                panic!("the first copy failed on Unix: {e}");
            }
            assert_eq!(code(&e), "io", "{e}");
            assert!(!out.join("a").exists(), "a partial project was published");
            assert_eq!(claims, 2);
        }
    }
    assert!(!dead.exists() && !claimed.exists());
    assert!(temps(&out).is_empty(), "{:?}", temps(&out));
    // The next copy into the same parent is unaffected.
    check_copy(&store.copy_to(&Target::new(&out, "c"), |_| Ok(()), plain_publish).unwrap(), &before);
    assert!(temps(&out).is_empty());
}

/// REQ-013: when `publish` fails after the rename, the copy is taken back only if the folder
/// at the target is still the copy; another folder there is left alone.
#[test]
fn rollback_after_publish_failure_checks_the_target_identity() {
    let t = TempDir::new("back");
    let store = source(&t.0, 2, 3, 0);
    let out = t.0.join("out");
    std::fs::create_dir(&out).unwrap();
    let target = out.join("p_copy");
    let e = store
        .copy_to(
            &Target::new(&out, "p_copy"),
            |_| Ok(()),
            |rename| {
                rename().unwrap();
                // Someone moves the published copy away and puts their own folder there.
                std::fs::rename(&target, out.join("moved")).unwrap();
                std::fs::create_dir(&target).unwrap();
                std::fs::write(target.join("keep.txt"), b"mine").unwrap();
                Err(TxnError::Io(std::io::Error::other("source commit failed")))
            },
        )
        .unwrap_err();
    assert_eq!(code(&e), "io");
    assert_eq!(std::fs::read(target.join("keep.txt")).unwrap(), b"mine");
    assert!(out.join("moved").join("format").exists(), "the moved copy is not touched either");
    assert!(temps(&out).is_empty());
}

/// Somebody's file deep in a folder that looks like a leftover copy keeps the folder, and the user is told.
#[test]
fn a_file_below_the_blobs_keeps_the_folder() {
    let t = TempDir::new("below");
    let store = source(&t.0, 1, 1, 0);
    let out = t.0.join("out");
    let shard = "blobs/sha256/ab/cd";
    let blob = "ab".repeat(32);
    let cases = [
        ("blobs/mine/thesis.odt".to_owned(), false),
        ("blobs/thesis.odt".to_owned(), false),
        (format!("{shard}/thesis.odt"), false),
        (format!("{shard}/{blob}/x"), false),
        (format!("blobs/sha256/{blob}"), false),
        (format!("blobs/tmp/{}/x", "0".repeat(32)), false),
        ("kernels/ab/cd/thesis.odt".to_owned(), false),
        ("tmp/thesis.odt".to_owned(), false),
        (format!("{shard}/{blob}"), true),
        (format!("blobs/tmp/{}", "0".repeat(32)), true),
        (format!("kernels/ab/{blob}"), true),
    ];
    let (mut kept, mut gone) = (Vec::new(), Vec::new());
    for (n, (file, ours)) in cases.iter().enumerate() {
        for dead in ["", "dead-"] {
            let name = format!("{COPY_PREFIX}{dead}{n:032x}");
            let file = out.join(&name).join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, b"x").unwrap();
            if *ours {
                gone.push(file)
            } else {
                kept.push((name, file))
            }
        }
    }
    let target = Target::new(&out, "a");
    let made = store.copy_into(&target, |_| Ok(()), plain_publish).unwrap();
    kept.sort();
    let told: Vec<_> = kept.iter().map(|(name, _)| StoreWarning::ForeignFolder(name.clone())).collect();
    assert_eq!(made.warnings(), told);
    assert!(kept.iter().all(|(_, file)| file.exists()) && !gone.iter().any(|file| file.exists()));
}

/// A link is not of the store, also with the name of a blob, of a kernel or of a file of the project.
#[cfg(unix)]
#[test]
fn a_link_keeps_the_folder() {
    let t = TempDir::new("links");
    let store = source(&t.0, 1, 1, 0);
    let out = t.0.join("out");
    let mine = t.0.join("mine");
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::write(mine.join("thesis.odt"), b"x").unwrap();
    let blob = format!("blobs/sha256/ab/cd/{}", "ab".repeat(32));
    let mut kept = Vec::new();
    for (n, link) in [blob.as_str(), "kernels/ab/cd", "tmp/ab", "blobs/tmp/ab", DB_FILE].into_iter().enumerate() {
        for (m, target) in [mine.clone(), mine.join("thesis.odt"), mine.join("none")].iter().enumerate() {
            let name = format!("{COPY_PREFIX}dead-{:032x}", n * 10 + m);
            let link = out.join(&name).join(link);
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(target, &link).unwrap();
            kept.push((name, link));
        }
    }
    let made = store.copy_into(&Target::new(&out, "a"), |_| Ok(()), plain_publish).unwrap();
    kept.sort();
    let told: Vec<_> = kept.iter().map(|(name, _)| StoreWarning::ForeignFolder(name.clone())).collect();
    assert_eq!(made.warnings(), told);
    assert!(kept.iter().all(|(_, link)| link.symlink_metadata().is_ok()));
}

/// Cleanup goes by what is in a folder and not only by its name: a folder with anything that the
/// store does not write, or whose lock a process holds, stays as it is.
#[test]
fn cleanup_leaves_the_folders_of_others() {
    let t = TempDir::new("others");
    let store = source(&t.0, 1, 1, 0);
    let out = t.0.join("out");
    let name = |dead: &str, n: u32| out.join(format!("{COPY_PREFIX}{dead}{n:032x}"));
    let folder = |path: &Path, file: &str| {
        std::fs::create_dir_all(path.join("blobs")).unwrap();
        std::fs::write(path.join(file), b"x").unwrap();
    };
    let mut kept = Vec::new();
    for (i, dead) in ["", "dead-"].into_iter().enumerate() {
        let i = i as u32 * 10;
        // A file the store does not know, a folder where it has a file, and a file where it has a folder.
        folder(&name(dead, i), "thesis.odt");
        std::fs::create_dir_all(name(dead, i + 1).join(DB_FILE)).unwrap();
        std::fs::create_dir_all(name(dead, i + 2)).unwrap();
        std::fs::write(name(dead, i + 2).join("blobs"), b"x").unwrap();
        kept.extend([name(dead, i), name(dead, i + 1), name(dead, i + 2)]);
        folder(&name(dead, i + 3), DB_FILE);
        std::fs::create_dir_all(name(dead, i + 4)).unwrap();
    }
    let held = name("dead-", 99);
    folder(&held, "lock");
    // Open for writing, as the store holds it: that is what is noticed on Windows.
    let lock = std::fs::File::options().read(true).write(true).open(held.join("lock")).unwrap();
    lock.lock().unwrap();
    kept.push(held.clone());
    let before: Vec<_> = kept.iter().map(|k| std::fs::read_dir(k).unwrap().count()).collect();

    store.copy_to(&Target::new(&out, "a"), |_| Ok(()), plain_publish).unwrap();
    kept.sort();
    let mut left = temps(&out);
    left.sort();
    let expected: Vec<_> = kept.iter().map(|k| k.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(left.iter().map(|l| l.to_string()).collect::<Vec<_>>(), expected);
    assert_eq!(kept.len(), before.len());
    assert!(!kept.iter().any(|k| k != &held && k.join("lock").exists()), "a lock file was put into one");
    drop(lock);
    store.copy_to(&Target::new(&out, "b"), |_| Ok(()), plain_publish).unwrap();
    assert!(!held.exists(), "once released it is cleaned up");
}

/// The table or index of the last page, and the file's length. Rows go to one or the other in turn.
fn last_page(db: &Path) -> (String, u64) {
    let conn = rusqlite::Connection::open(db).unwrap();
    let owner = conn.query_row("SELECT name FROM dbstat ORDER BY pageno DESC LIMIT 1", [], |r| r.get(0)).unwrap();
    drop(conn);
    (owner, std::fs::metadata(db).unwrap().len())
}

/// `CORE.STO.LAYOUT`: a database that lost its last bytes is refused, whatever its last page holds. SQLite reads
/// the missing bytes as zeros, and `quick_check` accepts most of these files.
#[test]
fn a_database_without_its_last_bytes_is_refused() {
    let t = TempDir::new("short");
    let project = t.0.join("src");
    let db = project.join("project.db");
    drop(source(&t.0, 1, 1, 0));
    let mut owners = std::collections::BTreeMap::new();
    for i in 1..60 {
        let store = Store::open(&project, OpenMode::Write).unwrap();
        commit_entry(&store, i, &[bytes(i + 1, 40), bytes(i + 100, 40)]);
        drop(store);
        let (owner, len) = last_page(&db);
        if owners.insert(owner.clone(), ()).is_some() {
            continue;
        }
        let whole = std::fs::read(&db).unwrap();
        for lost in [1, 100, 200, 1000] {
            std::fs::write(&db, &whole[..whole.len() - lost]).unwrap();
            for mode in [OpenMode::Read, OpenMode::Write] {
                let e = Store::open(&project, mode).unwrap_err();
                assert_eq!(e.code(), "schema_invalid", "{owner}, {lost}, {mode:?}: {e}");
            }
            assert_eq!(std::fs::metadata(&db).unwrap().len(), len - lost as u64);
        }
        // A file with something behind its end was not written by SQLite either.
        std::fs::write(&db, [&whole[..], &[0; 4096]].concat()).unwrap();
        assert_eq!(Store::open(&project, OpenMode::Write).unwrap_err().code(), "schema_invalid");

        // With a log the length alone says nothing: the missing page may be in the log.
        std::fs::write(&db, &whole).unwrap();
        let log = project.join("project.db-wal");
        let logged = |change: &str| {
            let writer = rusqlite::Connection::open(&db).unwrap();
            writer.execute_batch(&format!("PRAGMA wal_autocheckpoint=0; {change}")).unwrap();
            let bytes = std::fs::read(&log).unwrap();
            drop(writer);
            assert!(!bytes.is_empty());
            std::fs::write(&db, &whole).unwrap();
            bytes
        };
        let without = logged("PRAGMA user_version=0;");
        for lost in [1, 100, 1000, 4096] {
            std::fs::write(&db, &whole[..whole.len() - lost]).unwrap();
            std::fs::write(&log, &without).unwrap();
            for mode in [OpenMode::Read, OpenMode::Write] {
                let e = Store::open(&project, mode).unwrap_err();
                assert_eq!(e.code(), "schema_invalid", "{owner}, {lost}, {mode:?}, with a log: {e}");
            }
        }
        // Every page is in this one, as after a crash before the log was merged.
        std::fs::remove_file(&log).unwrap();
        std::fs::write(&db, &whole).unwrap();
        let all = logged("VACUUM;");
        std::fs::write(&db, &whole[..whole.len() - 4096 - 1]).unwrap();
        std::fs::write(&log, &all).unwrap();
        for mode in [OpenMode::Read, OpenMode::Write] {
            assert_eq!(entries(&Store::open(&project, mode).unwrap()).len() as u64, i + 1, "{owner}, {mode:?}");
        }
    }
    for table in ["entries", "entry_blobs"] {
        assert!(owners.contains_key(table), "the cases of this test: {owners:?}");
    }
    assert_eq!(entries(&Store::open(&project, OpenMode::Read).unwrap()).len(), 60);
}

/// The program's own store appears whole also where the file system has no no-replace rename, which a project
/// of the user does not. It takes the place of an empty folder and of nothing else.
#[test]
fn an_own_store_needs_no_special_rename() {
    let t = TempDir::new("own");
    let none = || StoreError::RenameUnsupported;
    let log = fail_at(CopyStep::BeforeRename, none);
    let e = Store::create_into(&Target::new(&t.0, "project"), |_| Ok(())).unwrap_err();
    assert_eq!(code(&e), "rename_unsupported");
    let own = t.0.join("not/there/settings");
    Store::create_own(&own).unwrap();
    assert!(log.borrow().ends_with(&[CopyStep::BeforeRename, CopyStep::Renamed, CopyStep::IdentityChecked]));
    let uuid = |root: &Path| Store::open(root, OpenMode::Write).unwrap().location().uuid().to_owned();
    let first = uuid(&own);
    // Made by somebody else meanwhile: that one stays.
    Store::create_own(&own).unwrap();
    assert_eq!(uuid(&own), first);

    let empty = t.0.join("empty");
    std::fs::create_dir(&empty).unwrap();
    Store::create_own(&empty).unwrap();
    uuid(&empty);
    // Something appears between the look and the rename.
    let late = t.0.join("late");
    let place = late.clone();
    set_copy_hook(Some(Box::new(move |s| {
        if s == CopyStep::BeforeRename {
            std::fs::create_dir(&place).unwrap();
            std::fs::write(place.join("mine"), b"x").unwrap();
        }
    })));
    Store::create_own(&late).unwrap();
    set_copy_hook(None);
    set_copy_fault(None);
    assert_eq!(std::fs::read_dir(&late).unwrap().count(), 1);
    assert!(temps(&t.0).is_empty());
}

fn is_lost(w: &StoreWarning) -> bool {
    matches!(w, StoreWarning::LogLost)
}

/// CORE.STO.LAYOUT, REQ-016: a folder that was copied without its log opens, and the person is told that the
/// last commits are missing. With the log nothing is lost, and nobody is told anything.
#[test]
fn a_lost_log_is_told_once() {
    let t = TempDir::new("lost-log");
    let root = t.0.join("src");
    drop(source(&t.0, 3, 4, 0));
    let writer = Store::open(&root, OpenMode::Write).unwrap();
    commit_entry(&writer, 4, &[b"last".to_vec()]);
    let copy = |name: &str, change: &dyn Fn(&Path)| {
        let to = t.0.join(name);
        copy_folder(&root, &to);
        change(&to.join(format!("{DB_FILE}-wal")));
        to
    };
    let cut = |log: &Path| {
        let bytes = std::fs::read(log).unwrap();
        std::fs::write(log, &bytes[..bytes.len() / 2]).unwrap();
    };
    let whole = copy("whole", &|_| {});
    let lost = copy("lost", &|log| std::fs::remove_file(log).unwrap());
    let lost_and_read = copy("lost-read", &|log| std::fs::remove_file(log).unwrap());
    let half = copy("half", &cut);
    let no_index = copy("no-index", &|log| std::fs::remove_file(log.with_file_name(format!("{DB_FILE}-shm"))).unwrap());
    // Beside a program that has the project open.
    assert!(!Store::open(&root, OpenMode::Read).unwrap().lock_warnings().iter().any(is_lost));
    drop(writer);
    let told = |root: &Path, mode| {
        let store = Store::open(root, mode).unwrap();
        (store.lock_warnings().iter().any(is_lost), entries(&store).len())
    };
    assert_eq!(told(&whole, OpenMode::Write), (false, 4));
    assert_eq!(told(&no_index, OpenMode::Write), (false, 4));
    assert_eq!(told(&lost, OpenMode::Write), (true, 3));
    assert_eq!(told(&lost, OpenMode::Write), (false, 3), "the trace is gone");
    assert_eq!(told(&lost_and_read, OpenMode::Read), (true, 3));
    assert_eq!(told(&half, OpenMode::Write), (true, 3));
    assert_eq!(told(&root, OpenMode::Write), (false, 4));
}
