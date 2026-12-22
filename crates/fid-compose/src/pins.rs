//! The files a program run recorded when it started, for the steps that read them.
//!
//! A run says in its record which bytes it read, so its steps must read just those: another program
//! may write the file while an operator clamps the part. On the bus of a run, a recorded file is
//! opened **once** for a step, copied to a scratch file while its digest is taken, and compared. The
//! step gets the copy. So what was compared is what is read, whatever happens to the file meanwhile.
//! A file that is another one by now refuses the step.
//!
//! The copy has no name and goes with the last handle on it. It needs the space of the file.

use fid_canon::Sha256Hasher;
use fid_run::exec::cmd::{INPUT_CHANGED, SHARED_FILE_CHANGED};
use fid_run::RunRecord;
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// See the module docs.
pub(crate) struct Pins {
    files: BTreeMap<String, (&'static str, Digest)>,
    /// Where the copies are.
    scratch: PathBuf,
    refused: Mutex<Option<(&'static str, String)>>,
}

impl Pins {
    pub(crate) fn new(record: &RunRecord, scratch: &Path) -> Pins {
        let inputs = record.inputs().values().map(|i| (&i.handle, i.sha256));
        let own = inputs.chain(record.step_files().iter().map(|(f, d)| (f, *d)));
        let mut files: BTreeMap<_, _> = own.map(|(f, d)| (f.clone(), (INPUT_CHANGED, d))).collect();
        files.extend(record.shared_files().iter().map(|(f, d)| (f.clone(), (SHARED_FILE_CHANGED, *d))));
        Pins { files, scratch: scratch.to_owned(), refused: Mutex::new(None) }
    }

    /// What the reader of `handle` gets for the opened `file`: a file the run did not record is none
    /// of its business.
    pub(crate) fn pass(&self, handle: &str, mut file: File) -> io::Result<File> {
        let Some((code, recorded)) = self.files.get(handle) else { return Ok(file) };
        std::fs::create_dir_all(&self.scratch)?;
        let mut copy = tempfile::tempfile_in(&self.scratch)?;
        let mut hash = Sha256Hasher::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            let part = buf.get(..n).unwrap_or_default();
            hash.update(part);
            copy.write_all(part)?;
        }
        if Digest::from_bytes(hash.finalize_bytes()) != *recorded {
            let what = format!("{handle} is not the file it was when the run started");
            if let Ok(mut refused) = self.refused.lock() {
                *refused = Some((code, what.clone()));
            }
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{code}: {what}")));
        }
        copy.seek(SeekFrom::Start(0))?;
        Ok(copy)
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
        let files = BTreeMap::from([("root:in/a.csv".to_owned(), (INPUT_CHANGED, digest))]);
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
}
