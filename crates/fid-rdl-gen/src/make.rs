//! From the generator families to a release directory (spec node `UNC.RDL.GEN.MAKE`).
//!
//! 1. [`generate`] makes the cases of every family for one seed, and [`write_draft`] writes their
//!    records and points. The cross-checks are still open.
//! 2. An oracle outside this crate (`tools/rdl/cross_check.py`) reads that directory and writes its
//!    own results.
//! 3. [`candidate`] takes the generated cases again, not the directory, so nothing that happened to
//!    the draft can get into the release. It enters the agreement in the records
//!    ([`crate::finalize_rdl_datasets`]) and freezes them ([`RdlRelease::freeze`]) under a name that
//!    is reserved for candidates: the release itself is frozen by a human maintainer
//!    (`UNC.RDL.FREEZE.CMD`).

use crate::geom::{self, GeomFamily};
use crate::ls::{self, Family, LsError};
use crate::stress::{self, StressFamily};
use crate::xcheck::{finalize_rdl_datasets, OracleResultFile, XCheckError, MAX_ORACLE_FILE_BYTES};
use crate::{GeneratedCase, Hp};
use fid_rdl::{input_path, record_path, RdlDataset, RdlError, RdlRelease, RdlStore, ReleaseError, RELEASE_FILE};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Most cases at one grid point: the number in the ID of a record has four digits.
pub const MAX_CASES: u32 = 9999;
/// The oracle whose results [`candidate`] takes.
pub const ORACLE_ID: &str = "rdl-oracle.null-space-decimal";
/// The code of that oracle, in the order in which its version is the digest of it.
const ORACLE_CODE: [&[u8]; 4] = [
    include_bytes!("../../../tools/rdl/cross_check.py"),
    include_bytes!("../../../fixtures/rdl/gen/lsnull/make_fixtures.py"),
    include_bytes!("../../../fixtures/rdl/gen/geom/make_fixtures.py"),
    include_bytes!("../../../fixtures/rdl/gen/stress/make_fixtures.py"),
];
/// Largest difference between a reference value and that of the oracle, in metres or radians. The
/// test uncertainty in a record is far larger, because it covers the rounding of the points, so
/// agreement within it would not show that the reference was computed to its 50 digits.
pub const MAX_DEVIATION: &str = "1e-50";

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
    /// Not 1 to [`MAX_CASES`] cases.
    Cases,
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
    Record(RdlError),
    /// The oracle disagrees, has no result for a record, or its file is invalid.
    CrossCheck(XCheckError),
    /// The results are not those of this version of the oracle.
    OtherOracle {
        found: String,
    },
    /// The oracle has results for records that were not generated here.
    OtherRecords {
        count: usize,
    },
    /// The oracle agrees within the test uncertainty, but not to [`MAX_DEVIATION`].
    Deviation {
        ids: Vec<String>,
    },
    /// The name is not one that is reserved for candidates.
    NotACandidate,
    Release(ReleaseError),
}

impl MakeError {
    /// The caller asked for something that there is not, so no work was done.
    pub fn is_usage(&self) -> bool {
        matches!(self, MakeError::NoFamily { .. } | MakeError::Cases | MakeError::NotACandidate)
    }
}

impl fmt::Display for MakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MakeError::Generate { family, error } => write!(f, "{family}: {error}"),
            MakeError::NoFamily { name } => write!(f, "there is no family {name}"),
            MakeError::Cases => write!(f, "1 to {MAX_CASES} cases can be made"),
            MakeError::Io { path, error } => write!(f, "{}: {error}", path.display()),
            MakeError::TooLarge { path } => write!(f, "{}: too large", path.display()),
            MakeError::NotEmpty { path } => write!(f, "{}: not empty", path.display()),
            MakeError::Record(error) => error.fmt(f),
            MakeError::CrossCheck(error) => error.fmt(f),
            MakeError::OtherOracle { found } => {
                write!(f, "the results are of {found}, not of {ORACLE_ID} {}", oracle_version())
            }
            MakeError::OtherRecords { count } => {
                write!(f, "the oracle has results for {count} records that this seed and these families do not give")
            }
            MakeError::Deviation { ids } => write!(f, "differ by more than {MAX_DEVIATION}: [{}]", ids.join(", ")),
            MakeError::NotACandidate => f.write_str(
                "the name has to be like rdl-release-0.1.0-candidate.1: only a human maintainer freezes a release",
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

/// The version of the oracle: the start of the digest of its code.
pub fn oracle_version() -> String {
    let digests: String = ORACLE_CODE.iter().map(|code| sha256_hex(code)).collect();
    sha256_hex(digests.as_bytes())[..32].to_string()
}

fn sha256_hex(bytes: &[u8]) -> String {
    fid_canon::digest_bytes(bytes).to_string().trim_start_matches("sha256:").to_string()
}

/// `cases` cases of each of `families` (all if there is none), at every point of its grid, with the
/// default parameters and the same seed.
pub fn generate(seed: u64, cases: u32, families: &[String]) -> Result<Vec<GeneratedCase>, MakeError> {
    let known =
        |n: &str| Family::parse(n).is_some() || GeomFamily::parse(n).is_some() || StressFamily::parse(n).is_some();
    if let Some(name) = families.iter().find(|n| !known(n)) {
        return Err(MakeError::NoFamily { name: name.clone() });
    }
    if !(1..=MAX_CASES).contains(&cases) {
        return Err(MakeError::Cases);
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
pub fn write_files<'a>(dir: &Path, files: impl IntoIterator<Item = (String, &'a [u8])>) -> Result<(), MakeError> {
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

/// Reads a file of at most `limit` bytes.
pub fn read_file(path: &Path, limit: usize) -> Result<Vec<u8>, MakeError> {
    let file = std::fs::File::open(path).map_err(io(path))?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(io(path))?;
    if bytes.len() > limit {
        return Err(MakeError::TooLarge { path: path.to_owned() });
    }
    Ok(bytes)
}

/// Path and bytes of the record and of its points.
fn files_of(record: &RdlDataset, points: &[u8]) -> Result<Vec<(String, Vec<u8>)>, MakeError> {
    let mut files = vec![(record_path(&record.digest()), record.canonical_bytes().map_err(MakeError::Record)?)];
    files.extend(record.inputs().iter().map(|input| (input_path(&input.digest), points.to_vec())));
    Ok(files)
}

/// Writes the records of `cases` to `records/` and their points to `inputs/` below `dir`.
pub fn write_draft(dir: &Path, cases: &[GeneratedCase]) -> Result<(), MakeError> {
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for case in cases {
        files.extend(files_of(case.record(), case.points_blob())?);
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
    /// The paths in the release directory in the order in which they are written: the release file
    /// is the last, so that a directory without it is known to be incomplete.
    pub fn paths(&self) -> Vec<String> {
        self.files.keys().cloned().chain([RELEASE_FILE.to_string()]).collect()
    }

    /// Writes the release directory to `dir`, in the order of [`Candidate::paths`].
    pub fn write(&self, dir: &Path) -> Result<(), MakeError> {
        let release = self.release.canonical_bytes()?;
        let file = |path: String| {
            let bytes = self.files.get(&path).map_or(release.as_slice(), Vec::as_slice);
            (path, bytes)
        };
        write_files(dir, self.paths().into_iter().map(file))
    }
}

/// `rdl-release-<version>-candidate.<n>`. Freezing checks the rest of the name.
fn is_candidate(name: &str) -> bool {
    let number = name.split_once("-candidate.").map(|(_, number)| number);
    number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Makes the candidate `name` from generated cases and the results of the oracle in the file
/// `oracle`, which has to agree with every record and to have results for no other.
pub fn candidate(cases: &[GeneratedCase], oracle: &Path, name: &str) -> Result<Candidate, MakeError> {
    if !is_candidate(name) {
        return Err(MakeError::NotACandidate);
    }
    let oracle =
        OracleResultFile::from_json(&read_file(oracle, MAX_ORACLE_FILE_BYTES)?).map_err(MakeError::CrossCheck)?;
    if oracle.oracle_id != ORACLE_ID || oracle.oracle_version != oracle_version() {
        return Err(MakeError::OtherOracle { found: format!("{} {}", oracle.oracle_id, oracle.oracle_version) });
    }
    let mut records: Vec<RdlDataset> = cases.iter().map(|case| case.record().clone()).collect();
    let digests: BTreeSet<Digest> = records.iter().map(RdlDataset::digest).collect();
    let count = oracle.entries.keys().filter(|digest| !digests.contains(digest)).count();
    if count > 0 {
        return Err(MakeError::OtherRecords { count });
    }
    let checks = finalize_rdl_datasets(&mut records, &oracle, true).map_err(MakeError::CrossCheck)?;
    let small = |text: &str| Some(Hp::parse_decimal(text).ok()? <= Hp::parse_decimal(MAX_DEVIATION).ok()?);
    let large = records.iter().zip(&checks).filter(|(_, c)| c.max_dev_decimal.as_deref().and_then(small) != Some(true));
    let ids: Vec<String> = large.map(|(record, _)| record.id().to_string()).collect();
    if !ids.is_empty() {
        return Err(MakeError::Deviation { ids });
    }

    let mut store = RdlStore::new();
    let mut ids = Vec::new();
    let mut files = BTreeMap::new();
    for (record, case) in records.into_iter().zip(cases) {
        files.extend(files_of(&record, case.points_blob())?);
        ids.push(record.id().to_string());
        store.insert(record).map_err(MakeError::Record)?;
    }
    let release = RdlRelease::freeze(name, ids.iter().map(String::as_str), &store)?;
    Ok(Candidate { release, files })
}
