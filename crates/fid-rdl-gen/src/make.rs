//! From the generator families to a release directory (spec node `UNC.RDL.GEN.MAKE`).
//!
//! 1. [`generate`] makes the cases of every family for one seed, and [`write_draft`] writes their
//!    records and points. The cross-checks are still open.
//! 2. An oracle outside this crate (`tools/rdl/cross_check.py`) reads that directory and writes its
//!    own results.
//! 3. [`candidate`] enters the agreement in the records ([`crate::finalize_rdl_datasets`]) and
//!    freezes them ([`RdlRelease::freeze`]). It only takes names with a pre-release part: the
//!    release itself is frozen by a human maintainer (`UNC.RDL.FREEZE.CMD`).

use crate::geom::{self, GeomFamily};
use crate::ls::{self, Family, LsError};
use crate::stress::{self, StressFamily};
use crate::xcheck::{finalize_rdl_datasets, OracleResultFile, XCheckError, MAX_ORACLE_FILE_BYTES};
use crate::GeneratedCase;
use fid_rdl::{
    check_input, input_path, record_path, RdlDataset, RdlError, RdlRelease, RdlStore, ReleaseError, MAX_RECORD_BYTES,
    RELEASE_FILE,
};
use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Largest file of points, in bytes: far more than [`crate::MAX_POINTS`] points need.
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;

/// Why no draft or candidate was made.
#[derive(Debug)]
pub enum MakeError {
    /// A generator family refused.
    Generate {
        family: &'static str,
        error: LsError,
    },
    /// No family has this name.
    NoFamily {
        name: String,
    },
    Io {
        path: PathBuf,
        error: std::io::Error,
    },
    /// The file is larger than its kind may be.
    TooLarge {
        path: PathBuf,
    },
    /// The directory to write to has something in it.
    NotEmpty {
        path: PathBuf,
    },
    /// A file of the draft is not named by its digest.
    Misnamed {
        path: PathBuf,
    },
    Record {
        path: PathBuf,
        error: RdlError,
    },
    /// The oracle disagrees, has no result for a record, or its file is invalid.
    CrossCheck(XCheckError),
    /// The name is that of a release and not of a candidate.
    NotACandidate,
    Release(ReleaseError),
}

impl fmt::Display for MakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MakeError::Generate { family, error } => write!(f, "{family}: {error}"),
            MakeError::NoFamily { name } => write!(f, "there is no family {name}"),
            MakeError::Io { path, error } => write!(f, "{}: {error}", path.display()),
            MakeError::TooLarge { path } => write!(f, "{}: too large", path.display()),
            MakeError::NotEmpty { path } => write!(f, "{}: not empty", path.display()),
            MakeError::Misnamed { path } => write!(f, "{}: its name is not its digest", path.display()),
            MakeError::Record { path, error } => write!(f, "{}: {error}", path.display()),
            MakeError::CrossCheck(error) => error.fmt(f),
            MakeError::NotACandidate => f.write_str(
                "the name needs a pre-release part, such as rdl-release-0.1.0-draft.1: only a human maintainer \
                 freezes a release",
            ),
            MakeError::Release(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for MakeError {}

impl From<ReleaseError> for MakeError {
    fn from(error: ReleaseError) -> Self {
        MakeError::Release(error)
    }
}

/// `cases` cases of each of `families` (all if there is none), at every point of its grid, with the
/// default parameters and the same seed.
pub fn generate(seed: u64, cases: u32, families: &[String]) -> Result<Vec<GeneratedCase>, MakeError> {
    let known =
        |n: &str| Family::parse(n).is_some() || GeomFamily::parse(n).is_some() || StressFamily::parse(n).is_some();
    if let Some(name) = families.iter().find(|n| !known(n)) {
        return Err(MakeError::NoFamily { name: name.clone() });
    }
    let wanted = |name: &str| families.is_empty() || families.iter().any(|f| f == name);
    let mut out = Vec::new();
    for f in Family::ALL.into_iter().filter(|f| wanted(f.name())) {
        let made = ls::generate(f, &f.default_params(), seed, cases);
        out.extend(made.map_err(|error| MakeError::Generate { family: f.name(), error })?);
    }
    for f in GeomFamily::ALL.into_iter().filter(|f| wanted(f.name())) {
        let made = geom::generate(f, &f.default_params(), seed, cases);
        let made = made.map_err(|error| MakeError::Generate { family: f.name(), error })?;
        out.extend(made.cases().iter().map(|c| c.case().clone()));
    }
    for f in StressFamily::ALL.into_iter().filter(|f| wanted(f.name())) {
        let made = stress::generate(f, &f.default_params(), seed, cases);
        let made = made.map_err(|error| MakeError::Generate { family: f.name(), error })?;
        out.extend(made.cases().iter().map(|c| c.case().clone()));
    }
    Ok(out)
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> MakeError + '_ {
    move |error| MakeError::Io { path: path.to_owned(), error }
}

/// Writes `files` below `dir`, which must be empty or missing, in the order given.
fn write_files<'a>(dir: &Path, files: impl IntoIterator<Item = (String, &'a [u8])>) -> Result<(), MakeError> {
    std::fs::create_dir_all(dir).map_err(io(dir))?;
    if std::fs::read_dir(dir).map_err(io(dir))?.next().is_some() {
        return Err(MakeError::NotEmpty { path: dir.to_owned() });
    }
    for (name, bytes) in files {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io(parent))?;
        }
        std::fs::write(&path, bytes).map_err(io(&path))?;
    }
    Ok(())
}

fn read_file(path: &Path, limit: usize) -> Result<Vec<u8>, MakeError> {
    let file = std::fs::File::open(path).map_err(io(path))?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(io(path))?;
    if bytes.len() > limit {
        return Err(MakeError::TooLarge { path: path.to_owned() });
    }
    Ok(bytes)
}

fn encoded(record: &RdlDataset) -> Result<Vec<u8>, MakeError> {
    let path = || PathBuf::from(record_path(&record.digest()));
    record.canonical_bytes().map_err(|error| MakeError::Record { path: path(), error })
}

/// Writes the records of `cases` to `records/` and their points to `inputs/` below `dir`.
pub fn write_draft(dir: &Path, cases: &[GeneratedCase]) -> Result<(), MakeError> {
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for case in cases {
        let record = case.record();
        files.insert(record_path(&record.digest()), encoded(record)?);
        for input in record.inputs() {
            files.insert(input_path(&input.digest), case.points_blob().to_vec());
        }
    }
    write_files(dir, files.iter().map(|(name, bytes)| (name.clone(), bytes.as_slice())))
}

/// A release that a human maintainer can check and freeze, and all files of its directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub release: RdlRelease,
    /// Path in the directory and content, without the release file.
    files: BTreeMap<String, Vec<u8>>,
}

impl Candidate {
    /// Writes the release directory to `dir`, the release file last.
    pub fn write(&self, dir: &Path) -> Result<(), MakeError> {
        let release = self.release.canonical_bytes()?;
        let files = self.files.iter().map(|(name, bytes)| (name.clone(), bytes.as_slice()));
        write_files(dir, files.chain([(RELEASE_FILE.to_string(), release.as_slice())]))
    }
}

/// Makes the candidate `name` from the draft in `draft` and the results of an oracle, which has to
/// agree with every record.
pub fn candidate(draft: &Path, oracle: &Path, name: &str) -> Result<Candidate, MakeError> {
    // The version of a valid name has a hyphen only before its pre-release part. Freezing refuses
    // a name that is not valid.
    if !name.trim_start_matches(fid_rdl::RELEASE_NAME_PREFIX).contains('-') {
        return Err(MakeError::NotACandidate);
    }
    let dir = draft.join("records");
    let mut records = Vec::new();
    let mut files = BTreeMap::new();
    let listed = std::fs::read_dir(&dir).map_err(io(&dir))?;
    let mut paths = listed.map(|e| e.map(|e| e.path())).collect::<Result<Vec<_>, _>>().map_err(io(&dir))?;
    paths.sort();
    for path in paths {
        let bytes = read_file(&path, MAX_RECORD_BYTES)?;
        let record = RdlDataset::from_json(&bytes).map_err(|error| MakeError::Record { path: path.clone(), error })?;
        if path != draft.join(record_path(&record.digest())) {
            return Err(MakeError::Misnamed { path });
        }
        for input in record.inputs() {
            let name = input_path(&input.digest);
            let path = draft.join(&name);
            let points = read_file(&path, MAX_INPUT_BYTES)?;
            check_input(input, &points).map_err(|_| MakeError::Misnamed { path })?;
            files.insert(name, points);
        }
        records.push(record);
    }
    let oracle =
        OracleResultFile::from_json(&read_file(oracle, MAX_ORACLE_FILE_BYTES)?).map_err(MakeError::CrossCheck)?;
    finalize_rdl_datasets(&mut records, &oracle, true).map_err(MakeError::CrossCheck)?;

    let mut store = RdlStore::new();
    let mut ids = Vec::new();
    for record in records {
        files.insert(record_path(&record.digest()), encoded(&record)?);
        ids.push(record.id().to_string());
        let path = dir.clone();
        store.insert(record).map_err(|error| MakeError::Record { path, error })?;
    }
    let release = RdlRelease::freeze(name, ids.iter().map(String::as_str), &store)?;
    Ok(Candidate { release, files })
}
