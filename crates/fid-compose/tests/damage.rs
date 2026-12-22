//! A project whose files were changed or lost outside the program does not open as if nothing had
//! happened (AUTO.SURF.COMPOSE, CORE.PRJ.LIFE.META): one byte in a payload, an entry or the
//! project's identity is found when the project is opened, not only by `journal.verify_chain@1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::{digest_bytes, CValue};
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::Outcome;
use std::fs;
use std::path::{Path, PathBuf};

/// A project with an identity, the parts A and B, and B undone: its payload is in the journal and
/// not on the way to the state that is shown.
struct Project(PathBuf);

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for item in fs::read_dir(from).unwrap() {
        let from = item.unwrap().path();
        let to = to.join(from.file_name().unwrap());
        if from.is_dir() {
            copy(&from, &to);
        } else {
            fs::copy(from, to).unwrap();
        }
    }
}

impl Project {
    fn new(name: &str) -> Project {
        let p = Project(temp_dir(name));
        let made = host(plain_host(), PortKind::Cli, p.roots());
        let mut t = tracker(made.into_transport());
        let target = obj(&[("target", CValue::Str("root:work/p".into())), ("label", CValue::Str("P".into()))]);
        assert_eq!(send(&mut t, "project.create_project@1", target).outcome, Outcome::Committed);
        drop(t);
        let mut h = host(plain_host(), PortKind::Cli, p.roots());
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        let mut t = tracker(h.into_transport());
        for label in ["Part-A", "Part-B"] {
            let made = send(&mut t, "project.create_part@1", obj(&[("label", CValue::Str(label.into()))]));
            assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
        }
        assert_eq!(send(&mut t, "journal.undo@1", obj(&[])).outcome, Outcome::Committed);
        drop(t);
        copy(&p.0.join("p"), &p.0.join("whole"));
        assert_eq!(p.opens(), Ok(()));
        p
    }

    /// Takes back every damage.
    fn whole_again(&self) {
        fs::remove_dir_all(self.0.join("p")).unwrap();
        copy(&self.0.join("whole"), &self.0.join("p"));
    }

    fn roots(&self) -> fid_bus::policy::fs::Roots {
        roots("work", "export", &self.0)
    }

    /// Opens it for reading, which asks for less than opening it for writing.
    fn opens(&self) -> Result<(), String> {
        let open = |mode| {
            let mut h = host(plain_host(), PortKind::Cli, self.roots());
            h.open_project(ProjectRef::Handle("root:work/p".into()), mode).map(drop).map_err(|e| format!("{e:?}"))
        };
        let read = open(OpenMode::Read);
        assert_eq!(read.is_ok(), open(OpenMode::Write).is_ok(), "{read:?}");
        read
    }

    /// The stored object that holds `text`, or begins with it if it is the beginning of one.
    fn blob(&self, text: &str) -> PathBuf {
        let mut found = Vec::new();
        let mut folders = vec![self.0.join("p/blobs")];
        while let Some(folder) = folders.pop() {
            for item in fs::read_dir(folder).unwrap() {
                let path = item.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if String::from_utf8_lossy(&fs::read(&path).unwrap())
                    .find(text)
                    .is_some_and(|at| at == 0 || !text.starts_with('{'))
                {
                    found.push(path);
                }
            }
        }
        assert_eq!(found.len(), 1, "{text}: {found:?}");
        found.remove(0)
    }

    /// Replaces `old` everywhere by as many bytes in the file of the journal.
    fn in_journal(&self, old: &str, new: &str) {
        assert_eq!(old.len(), new.len());
        let file = self.0.join("p/project.db");
        let mut bytes = fs::read(&file).unwrap();
        let at: Vec<usize> =
            (0..=bytes.len() - old.len()).filter(|i| bytes[*i..].starts_with(old.as_bytes())).collect();
        assert!(!at.is_empty(), "{old}");
        for i in at {
            bytes[i..i + new.len()].copy_from_slice(new.as_bytes());
        }
        fs::write(&file, bytes).unwrap();
    }

    /// Puts another object in the place of the one that holds `text`, stored under its own digest
    /// and named by the journal's table, as if it had been committed.
    fn replaced(&self, text: &str, other: &str) {
        let old = self.blob(text);
        let bytes = String::from_utf8(fs::read(&old).unwrap()).unwrap().replace(text, other).into_bytes();
        let digest = digest_bytes(&bytes).to_string();
        let hex = digest.strip_prefix("sha256:").unwrap();
        let path = self.0.join("p/blobs/sha256").join(&hex[..2]).join(&hex[2..4]).join(hex);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        let was = old.file_name().unwrap().to_str().unwrap();
        self.in_journal(&format!("sha256:{was}"), &digest);
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Changes one bit of the last byte of `text` in the file.
fn flip(path: &PathBuf, text: &str) {
    let mut bytes = fs::read(path).unwrap();
    let at = bytes.windows(text.len()).position(|w| w == text.as_bytes()).unwrap() + text.len() - 1;
    bytes[at] ^= 1;
    let mut rights = fs::metadata(path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    rights.set_readonly(false);
    fs::set_permissions(path, rights).unwrap();
    fs::write(path, bytes).unwrap();
}

/// What the text of a stored object holds: the payloads of the parts and of the project's identity
/// entry, and the identity record that this entry names.
const A: &str = "\"label\":\"Part-A\"}";
const B: &str = "\"label\":\"Part-B\"}";
const IDENTITY: &str = "\"type\":\"ProjectIdentified\"";
const RECORD: &str = "{\"format\":\"fid-project-identity/1\"";

fn found(p: &Project, words: &str) {
    let refused = p.opens().unwrap_err();
    assert!(refused.contains(words), "{refused}");
    p.whole_again();
}

/// One changed bit in any object that the opening reads, also in a payload that is not on the way to
/// the state that is shown.
#[test]
fn a_changed_byte_in_a_payload_or_the_identity_is_found() {
    let p = Project::new("damage-byte");
    for text in [A, B, IDENTITY, RECORD] {
        flip(&p.blob(text), text);
        found(&p, "does not match it");
    }
}

/// A payload that the state needs must be there, and so must the identity. One of an undone command
/// may have been removed.
#[test]
fn a_missing_payload_is_found() {
    let p = Project::new("damage-lost");
    for text in [A, IDENTITY] {
        fs::remove_file(p.blob(text)).unwrap();
        found(&p, "not_found");
    }
    fs::remove_file(p.blob(RECORD)).unwrap();
    found(&p, "exactly one output, record and event");
    fs::remove_file(p.blob(B)).unwrap();
    assert_eq!(p.opens(), Ok(()));
}

/// An object under its right digest, but not the one that the entry was written with.
#[test]
fn another_payload_in_the_place_of_the_right_one_is_found() {
    let p = Project::new("damage-other");
    for text in ["Part-A", "Part-B"] {
        p.replaced(text, "Part-C");
        found(&p, "do not reproduce events_commit");
    }
}

#[test]
fn a_changed_byte_in_an_entry_is_found() {
    let p = Project::new("damage-entry");
    // One that nothing but the hash of the entry speaks of, in the command that made part A.
    let time = "\"seq\":\"3\",\"stream\":\"record\",\"time\":{\"mono_ns\"";
    p.in_journal(time, &time.replace("mono_ns", "mono_nt"));
    found(&p, "chain");
}

/// A second payload beside the right one, whichever of the two would be found first. One was checked and
/// the other shown.
#[test]
fn a_second_payload_of_an_entry_is_refused() {
    let p = Project::new("damage-second");
    let right = p.blob(A);
    let bytes = String::from_utf8(fs::read(&right).unwrap()).unwrap();
    let address = |text: &str| digest_bytes(text.as_bytes()).to_string();
    let entry = journal_headers(&p.0.join("p"))
        .iter()
        .filter(|h| text_at(h, &["command", "id"]).as_deref() == Some("project.create_part"))
        .map(|h| text_at(h, &["hash"]).unwrap())
        .next()
        .unwrap();
    for smaller in [true, false] {
        let forged = (0..)
            .map(|i| bytes.replacen("Part-A", "Forged", 2).replacen('{', &format!("{{\"a\":{i},"), 1))
            .find(|text| (address(text) < address(&bytes)) == smaller)
            .unwrap();
        let store = fid_store::Store::open(&p.0.join("p"), OpenMode::Write).unwrap();
        let mut txn = store.transaction();
        let blob = txn.put_blob(forged.into_bytes()).unwrap().digest().to_string();
        let row = [("entry_hash", entry.clone()), ("role", "payload".to_owned()), ("digest", blob)];
        txn.insert("entry_blobs", &row.map(|(k, v)| (k, fid_store::Value::Text(v))));
        txn.commit().unwrap();
        drop(store);
        found(&p, "has two payloads");
    }
}
