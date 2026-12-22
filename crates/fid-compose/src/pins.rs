//! The files a program run recorded when it started, for the steps that read them.
//!
//! A run says in its record which bytes it read, so its steps must read just those: another program
//! may write the file while an operator clamps the part. On the bus of a run, a recorded file is
//! opened **once** for a step, copied to a scratch file while its digest is taken, and compared. The
//! step gets the copy. So what was compared is what is read, whatever happens to the file meanwhile.
//! A file that is another one by now, or that cannot be opened any more, refuses the step. A reader that
//! opens its file twice gets two copies, each compared.
//!
//! The copy has no name and goes with the last handle on it. It needs the space of the file, and no
//! more: a file that has grown since the run started is refused before it is copied whole.
//!
//! Files that a command finds in a folder it is given are not in the record of the run and not compared.

use fid_canon::Sha256Hasher;
use fid_run::exec::cmd::{INPUT_CHANGED, SHARED_FILE_CHANGED};
use fid_run::RunRecord;
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The scratch copy of a recorded file could not be written: no fault of the file.
pub(crate) const COPY_FAILED: &str = "scratch_copy_failed";

/// A file of the run's record.
struct Pin {
    /// The code of a step that finds another one.
    code: &'static str,
    digest: Digest,
    /// Its size when the run started, if it could be seen.
    size: Option<u64>,
}

/// See the module docs.
pub(crate) struct Pins {
    files: BTreeMap<String, Pin>,
    /// Where the copies are.
    scratch: PathBuf,
    refused: Mutex<Option<(&'static str, String)>>,
}

impl Pins {
    /// The files of `record`; `size` says how large the file of a handle is now.
    pub(crate) fn new(record: &RunRecord, scratch: &Path, size: impl Fn(&str) -> Option<u64>) -> Pins {
        let inputs = record.inputs().values().map(|i| (&i.handle, i.sha256));
        let own = inputs.chain(record.step_files().iter().map(|(f, d)| (f, *d)));
        let pin = |f: &String, code, digest| (f.clone(), Pin { code, digest, size: size(f) });
        let mut files: BTreeMap<_, _> = own.map(|(f, d)| pin(f, INPUT_CHANGED, d)).collect();
        files.extend(record.shared_files().iter().map(|(f, d)| pin(f, SHARED_FILE_CHANGED, *d)));
        Pins { files, scratch: scratch.to_owned(), refused: Mutex::new(None) }
    }

    /// What the reader of `handle` gets for the opened `file`: a file the run did not record is none
    /// of its business.
    pub(crate) fn pass(&self, handle: &str, mut file: File) -> io::Result<File> {
        let Some(pin) = self.files.get(handle) else { return Ok(file) };
        let changed = || {
            let what = format!("{handle} is not the file it was when the run started");
            self.refuse(pin.code, what, io::ErrorKind::InvalidData)
        };
        let no_copy = |e: io::Error| {
            let what = format!("no copy of {handle} could be made in the folder tmp of the project: {e}");
            self.refuse(COPY_FAILED, what, e.kind())
        };
        // Some file systems say 0 for a file that has content.
        let limit = pin.size.filter(|s| *s > 0).unwrap_or(u64::MAX);
        if file.metadata()?.len() > limit {
            return Err(changed());
        }
        std::fs::create_dir_all(&self.scratch).map_err(no_copy)?;
        let mut copy = tempfile::tempfile_in(&self.scratch).map_err(no_copy)?;
        let (mut hash, mut size) = (Sha256Hasher::new(), 0u64);
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    self.lost(handle, &e.to_string());
                    return Err(e);
                }
            };
            size = size.saturating_add(n as u64);
            if size > limit {
                return Err(changed()); // somebody is still writing it
            }
            let part = buf.get(..n).unwrap_or_default();
            hash.update(part);
            copy.write_all(part).map_err(no_copy)?;
        }
        if Digest::from_bytes(hash.finalize_bytes()) != pin.digest {
            return Err(changed());
        }
        copy.seek(SeekFrom::Start(0)).map_err(no_copy)?;
        Ok(copy)
    }

    fn refuse(&self, code: &'static str, what: String, kind: io::ErrorKind) -> io::Error {
        let e = io::Error::new(kind, format!("{code}: {what}"));
        if let Ok(mut refused) = self.refused.lock() {
            *refused = Some((code, what));
        }
        e
    }

    /// The file `handle` could not be opened, because of `why`. If the run recorded it, that is a change
    /// like any other: it is gone, or was replaced in this moment.
    pub(crate) fn lost(&self, handle: &str, why: &str) {
        if let Some(pin) = self.files.get(handle) {
            self.refuse(pin.code, format!("{handle} cannot be read any more: {why}"), io::ErrorKind::NotFound);
        }
    }

    /// The refusal since this was asked last.
    pub(crate) fn refused(&self) -> Option<(&'static str, String)> {
        self.refused.lock().ok()?.take()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// The step reads what was compared, also when the file is written over in between, and a file the
    /// run did not record is passed on as it is.
    #[test]
    fn a_step_gets_the_bytes_that_were_compared() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("a.csv");
        std::fs::write(&at, "part 2").unwrap();
        let digest = Digest::from_bytes(fid_canon::digest_bytes(b"part 2").0);
        let pin = Pin { code: INPUT_CHANGED, digest, size: Some(6) };
        let files = BTreeMap::from([("root:in/a.csv".to_owned(), pin)]);
        let scratch = dir.path().join("tmp");
        let pins = Pins { files, scratch: scratch.clone(), refused: Mutex::new(None) };
        let read = |mut f: File| {
            let mut text = String::new();
            f.read_to_string(&mut text).map(|_| text)
        };
        let copy = pins.pass("root:in/a.csv", File::open(&at).unwrap()).unwrap();
        std::fs::write(&at, "part 1").unwrap();
        assert_eq!(read(copy).unwrap(), "part 2");
        assert_eq!(pins.refused(), None);
        assert_eq!(read(pins.pass("root:in/b.csv", File::open(&at).unwrap()).unwrap()).unwrap(), "part 1");

        let refused = pins.pass("root:in/a.csv", File::open(&at).unwrap()).unwrap_err();
        assert!(refused.to_string().starts_with("input_changed: root:in/a.csv"), "{refused}");
        assert_eq!(pins.refused().unwrap().0, INPUT_CHANGED);
        assert_eq!(pins.refused(), None, "told once");
        assert_eq!(std::fs::read_dir(scratch).unwrap().count(), 0, "a copy has no name");
    }

    /// A file that has grown is refused before it is copied, and a scratch folder that cannot be used is
    /// not taken for a fault of the file.
    #[test]
    fn a_grown_file_is_not_copied_and_a_bad_scratch_folder_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("a.csv");
        std::fs::write(&at, "part 2").unwrap();
        let digest = Digest::from_bytes(fid_canon::digest_bytes(b"part 2").0);
        let pin = Pin { code: INPUT_CHANGED, digest, size: Some(6) };
        let files = BTreeMap::from([("root:in/a.csv".to_owned(), pin)]);
        let scratch = dir.path().join("tmp");
        std::fs::write(&scratch, "a file").unwrap();
        let pins = Pins { files, scratch: scratch.clone(), refused: Mutex::new(None) };
        pins.pass("root:in/a.csv", File::open(&at).unwrap()).unwrap_err();
        let (code, what) = pins.refused().unwrap();
        assert_eq!(code, COPY_FAILED);
        assert!(what.contains("root:in/a.csv") && what.contains("tmp"), "{what}");

        // One that cannot be opened has changed too; a file the run did not record is not its business.
        pins.lost("root:in/a.csv", "it is gone");
        assert_eq!(pins.refused().unwrap().0, INPUT_CHANGED);
        pins.lost("root:in/b.csv", "it is gone");
        assert_eq!(pins.refused(), None);

        // The size is compared before anything is written: the scratch folder is still no folder.
        std::fs::write(&at, "part 22").unwrap();
        pins.pass("root:in/a.csv", File::open(&at).unwrap()).unwrap_err();
        assert_eq!(pins.refused().unwrap().0, INPUT_CHANGED);
    }
}
