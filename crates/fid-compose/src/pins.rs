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
//! A command may also open a file that neither the program nor the record names, because a list of files or
//! an expression does. A command that only reads gets it, as a copy too, and the outcome of the run says
//! which it was and what it held. A command that writes into the project does not get it
//! ([`UNRECORDED_FILE`]): its entry would hold values that nobody can trace.
//!
//! What a step of the run wrote is the run's own, and held like a file of the record: its digest is the
//! one that the command reports of what it wrote, and a later step gets those bytes or none.
//!
//! Files that a command finds in a folder it is given do not come through here.

use fid_canon::Sha256Hasher;
use fid_run::exec::cmd::{INPUT_CHANGED, SHARED_FILE_CHANGED};
use fid_run::{RunRecord, UnrecordedFile};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The scratch copy of a recorded file could not be written: no fault of the file.
pub(crate) const COPY_FAILED: &str = "scratch_copy_failed";

/// A command that writes into the project wanted a file that the record of the run does not name.
pub(crate) const UNRECORDED_FILE: &str = "unrecorded_file";
/// The most such files that the outcome of a run lists.
const MAX_UNRECORDED: usize = 1_000;
/// The longest handle in that list, in bytes.
const MAX_HANDLE_BYTES: usize = 4096;

/// The command that opens files now.
struct Now {
    step: String,
    writes: bool,
}

type Place = dyn Fn(&str) -> Option<PathBuf> + Send + Sync;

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
    /// Where a handle leads.
    place: Box<Place>,
    now: Mutex<Option<Now>>,
    /// The files that steps of the run wrote, with what they held then; `None` if the command did not say.
    made: Mutex<BTreeMap<PathBuf, Option<Digest>>>,
    unrecorded: Mutex<BTreeSet<UnrecordedFile>>,
}

impl Pins {
    /// The files of `record`; `place` says where a handle leads.
    pub(crate) fn new(
        record: &RunRecord,
        scratch: &Path,
        place: impl Fn(&str) -> Option<PathBuf> + Send + Sync + 'static,
    ) -> Pins {
        let size = |handle: &str| Some(std::fs::metadata(place(handle)?).ok()?.len());
        let inputs = record.inputs().values().map(|i| (&i.handle, i.sha256));
        let own = inputs.chain(record.step_files().iter().map(|(f, d)| (f, *d)));
        let pin = |f: &String, code, digest| (f.clone(), Pin { code, digest, size: size(f) });
        let mut files: BTreeMap<_, _> = own.map(|(f, d)| pin(f, INPUT_CHANGED, d)).collect();
        files.extend(record.shared_files().iter().map(|(f, d)| pin(f, SHARED_FILE_CHANGED, *d)));
        Pins::over(files, scratch, Box::new(place))
    }

    fn over(files: BTreeMap<String, Pin>, scratch: &Path, place: Box<Place>) -> Pins {
        Pins {
            files,
            scratch: scratch.to_owned(),
            refused: Mutex::default(),
            place,
            now: Mutex::default(),
            made: Mutex::default(),
            unrecorded: Mutex::default(),
        }
    }

    /// From here on a command of `step` opens the files; `writes` if it writes an entry. `None` between
    /// the steps.
    pub(crate) fn on(&self, step: Option<(String, bool)>) {
        if let Ok(mut now) = self.now.lock() {
            *now = step.map(|(step, writes)| Now { step, writes });
        }
    }

    /// A step of the run has written the file `handle`, with the content that the command reports. The
    /// file itself is not asked: another program may have replaced it since. Without a report no later
    /// step gets the file.
    pub(crate) fn wrote(&self, handle: &str, report: Option<Digest>) {
        if let (Some(at), Ok(mut made)) = ((self.place)(handle), self.made.lock()) {
            made.insert(at, report);
        }
    }

    /// The files that steps read and the record does not name.
    pub(crate) fn unrecorded(&self) -> Vec<UnrecordedFile> {
        self.unrecorded.lock().map(|u| u.iter().cloned().collect()).unwrap_or_default()
    }

    /// What the reader of `handle` gets for the opened `file` that the record does not name.
    fn unnamed(&self, handle: &str, file: File) -> io::Result<File> {
        let broken = || io::Error::other("a lock of the run's files is poisoned");
        let now = self.now.lock().map_err(|_| broken())?;
        // The start of the run reads nothing else, and the working branch has no pins.
        let Some(now) = now.as_ref() else { return Ok(file) };
        let own = {
            let made = self.made.lock().map_err(|_| broken())?;
            (self.place)(handle).and_then(|at| made.get(&at).copied())
        };
        if let Some(digest) = own {
            return match self.copy(handle, file, u64::MAX)? {
                Some((copy, now)) if Some(now) == digest => Ok(copy),
                _ => {
                    let what = format!("{handle} is not the file that an earlier step of the run wrote");
                    Err(self.refuse(INPUT_CHANGED, what, io::ErrorKind::InvalidData))
                }
            };
        }
        let refuse = |what: &str| {
            let what = format!("{handle} is no file that the program names{what}");
            Err(self.refuse(UNRECORDED_FILE, what, io::ErrorKind::InvalidData))
        };
        if now.writes {
            return refuse(", and this step writes into the project: make it a parameter of the program");
        }
        if handle.len() > MAX_HANDLE_BYTES {
            return refuse(", and its path is too long to list it");
        }
        let (copy, digest) = self.copy(handle, file, u64::MAX)?.ok_or_else(broken)?;
        let mut unrecorded = self.unrecorded.lock().map_err(|_| broken())?;
        if unrecorded.len() >= MAX_UNRECORDED {
            return refuse(", and the run has read too many of these to list them");
        }
        unrecorded.insert(UnrecordedFile { handle: handle.to_owned(), digest, step: now.step.clone() });
        Ok(copy)
    }

    /// What the reader of `handle` gets for the opened `file`.
    pub(crate) fn pass(&self, handle: &str, file: File) -> io::Result<File> {
        let Some(pin) = self.files.get(handle) else { return self.unnamed(handle, file) };
        // Some file systems say 0 for a file that has content.
        let limit = pin.size.filter(|s| *s > 0).unwrap_or(u64::MAX);
        match self.copy(handle, file, limit)? {
            Some((copy, digest)) if digest == pin.digest => Ok(copy),
            _ => {
                let what = format!("{handle} is not the file it was when the run started");
                Err(self.refuse(pin.code, what, io::ErrorKind::InvalidData))
            }
        }
    }

    /// A copy of `file` with its digest; `None` if it has more than `limit` bytes.
    fn copy(&self, handle: &str, mut file: File, limit: u64) -> io::Result<Option<(File, Digest)>> {
        let no_copy = |e: io::Error| {
            let what = format!("no copy of {handle} could be made in the folder tmp of the project: {e}");
            self.refuse(COPY_FAILED, what, e.kind())
        };
        if file.metadata()?.len() > limit {
            return Ok(None);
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
                return Ok(None); // somebody is still writing it
            }
            let part = buf.get(..n).unwrap_or_default();
            hash.update(part);
            copy.write_all(part).map_err(no_copy)?;
        }
        copy.seek(SeekFrom::Start(0)).map_err(no_copy)?;
        Ok(Some((copy, Digest::from_bytes(hash.finalize_bytes()))))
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
        let pins = Pins::over(files, &scratch, Box::new(|_| None));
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
        let pins = Pins::over(files, &scratch, Box::new(|_| None));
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

    /// A file that the record does not name is for a command that only reads, and the run says so
    /// afterwards. What the run wrote itself is its own.
    #[test]
    fn a_file_nobody_named_is_listed_or_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_owned();
        for name in ["listed.csv", "made.csv"] {
            std::fs::write(root.join(name), name).unwrap();
        }
        let place = root.clone();
        let place = move |handle: &str| Some(place.join(handle.strip_prefix("root:in/")?));
        let pins = Pins::over(BTreeMap::new(), &root.join("tmp"), Box::new(place));
        let open = |name: &str| pins.pass(&format!("root:in/{name}"), File::open(root.join(name)).unwrap());
        pins.on(Some(("1".into(), true)));
        open("listed.csv").unwrap_err();
        assert_eq!(pins.refused().unwrap().0, UNRECORDED_FILE);
        let own = Digest::from_bytes(fid_canon::digest_bytes(b"made.csv").0);
        pins.wrote("root:in/made.csv", None);
        open("made.csv").unwrap_err();
        assert_eq!(pins.refused().unwrap().0, INPUT_CHANGED);
        // Replaced before anybody looked at it: what the command reports counts, not the file.
        std::fs::write(root.join("made.csv"), "part 1").unwrap();
        pins.wrote("root:in/made.csv", Some(own));
        open("made.csv").unwrap_err();
        assert_eq!(pins.refused().unwrap().0, INPUT_CHANGED);
        std::fs::write(root.join("made.csv"), "made.csv").unwrap();
        open("made.csv").unwrap();
        assert_eq!(pins.unrecorded(), []);
        // Another program puts another file in its place.
        std::fs::write(root.join("made.csv"), "part 1").unwrap();
        open("made.csv").unwrap_err();
        let (code, what) = pins.refused().unwrap();
        assert!(code == INPUT_CHANGED && what.contains("an earlier step of the run wrote"), "{what}");
        std::fs::write(root.join("made.csv"), "made.csv").unwrap();

        pins.on(Some(("2".into(), false)));
        let mut text = String::new();
        open("listed.csv").unwrap().read_to_string(&mut text).unwrap();
        open("made.csv").unwrap();
        assert_eq!(text, "listed.csv");
        let digest = Digest::from_bytes(fid_canon::digest_bytes(b"listed.csv").0);
        let listed = UnrecordedFile { handle: "root:in/listed.csv".into(), digest, step: "2".into() };
        assert_eq!((pins.unrecorded(), pins.refused()), (vec![listed], None));
    }
}
