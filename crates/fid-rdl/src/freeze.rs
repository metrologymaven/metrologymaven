//! `rdl.freeze_release@1` and `rdl.show_release@1` (`UNC.RDL.FREEZE.CMD`): a person makes a release
//! of reference data that never changes, and anybody can read it.
//!
//! **Where the data sets come from.** The program has no store of data sets. A person names the
//! release directory they reviewed, usually a candidate of `fid-rdl-make`, and a selection of it.
//! Every selected record and every point file is read and checked against its digest before anything
//! is stored, so what is frozen is there and is what the records name.
//!
//! **Where the release goes.** The whole release file is in the event ([`FreezeEvent`]), with the
//! name and digest of the directory it was selected from. The journal entry says who froze it and
//! when. [`FrozenReleases`] is what the events of a project add up to. Nothing removes or replaces a
//! release: the command cannot be undone, and a taken name is refused.
//!
//! **Names.** A name with `candidate` in its pre-release part is refused, because it says that nobody
//! has approved the data. Names that differ only in upper and lower case are the same name, as they
//! would be the same file on some systems.
//!
//! What is frozen is the release file and not the records and points, which stay in the directory.

use crate::record::{obj, parse_id, Tier, MAX_RECORD_BYTES};
use crate::release::{
    check_input, input_path, parse_selection, record_path, release_name_ok, RdlRelease, ReleaseError,
    MAX_RELEASE_BYTES, RELEASE_FILE, RELEASE_NAME_PREFIX,
};
use crate::selftest::ReleaseFiles;
use crate::MAX_POINTS_BYTES;
use fid_canon::{to_canonical_bytes, CValue};
use fid_registry::{fid_command, fid_commands, FidSchema};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// `rdl.freeze_release@1`.
pub const FREEZE_RELEASE: &str = "rdl.freeze_release@1";
/// `rdl.show_release@1`.
pub const SHOW_RELEASE: &str = "rdl.show_release@1";
/// `schema` of a [`FreezeEvent`].
pub const FREEZE_SCHEMA: &str = "rdl-freeze/v1";

/// Most bytes of an event. The journal takes 8 MiB for an entry, and the rest is left for what is
/// around the members.
const MAX_EVENT_BYTES: usize = 8 * 1024 * 1024 - 64 * 1024;
/// Bytes of a member in the release file besides its ID: a digest, two keys and punctuation.
const MEMBER_BYTES: usize = 96;

/// Every refusal. A refused command stores nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FreezeError {
    /// Only a person freezes a release.
    PrincipalNotHuman,
    /// The name says that the release is a candidate.
    CandidateName,
    /// There is a release with this name, perhaps in other upper and lower case.
    ReleaseExists { name: String },
    /// No release has this name.
    ReleaseNotFound { name: String },
    /// The selection, the name or a data set is not one that can be frozen.
    Release(ReleaseError),
    /// A digest that the call gives is not one.
    DigestInvalid,
    /// Name and selection give another release than the one that was reviewed.
    ResultDiffers { found: Digest },
    /// The directory is not the one that was reviewed.
    SourceDiffers { found: Digest },
    /// The `release.json` of the directory is not a release.
    SourceInvalid(ReleaseError),
    /// The release does not fit in one entry of the journal.
    TooLarge,
    /// The points of this data set are not those that its record names.
    Points { id: String, error: ReleaseError },
    /// A file of the directory cannot be read.
    FileUnreadable { path: String, detail: String },
    /// The command was stopped.
    Cancelled,
    /// The journal did not take the event.
    Journal(String),
    /// Recorded events do not hold together.
    BadEvent(&'static str),
}

impl FreezeError {
    /// Stable code; that of the release for [`FreezeError::Release`].
    pub fn code(&self) -> &'static str {
        match self {
            FreezeError::PrincipalNotHuman => "principal_not_human",
            FreezeError::CandidateName => "candidate_name",
            FreezeError::ReleaseExists { .. } => "release_exists",
            FreezeError::ReleaseNotFound { .. } => "release_not_found",
            FreezeError::Release(e) | FreezeError::Points { error: e, .. } => e.code(),
            FreezeError::FileUnreadable { .. } => "file_unreadable",
            FreezeError::DigestInvalid => "digest_invalid",
            FreezeError::ResultDiffers { .. } => "result_differs",
            FreezeError::SourceDiffers { .. } => "source_differs",
            FreezeError::SourceInvalid(_) => "source_invalid",
            FreezeError::TooLarge => "release_too_large",
            FreezeError::Cancelled => "cancelled",
            FreezeError::Journal(_) => "journal_failed",
            FreezeError::BadEvent(_) => "bad_event",
        }
    }
}

impl fmt::Display for FreezeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            FreezeError::PrincipalNotHuman => write!(f, "{code}: only a person freezes a release"),
            FreezeError::CandidateName => {
                write!(f, "{code}: a candidate is what nobody has approved yet; freeze it under a name without that")
            }
            FreezeError::ReleaseExists { name } => write!(f, "{code}: {name}; a release never changes"),
            FreezeError::ReleaseNotFound { name } => write!(f, "{code}: {name}"),
            FreezeError::Release(e) => e.fmt(f),
            FreezeError::Points { id, error } => write!(f, "{error} ({id})"),
            FreezeError::FileUnreadable { path, detail } => {
                write!(f, "{code}: {path} in the folder is missing or cannot be read ({detail})")
            }
            FreezeError::Cancelled => f.write_str(code),
            FreezeError::ResultDiffers { found } => {
                write!(f, "{code}: this name and selection give {}, not the release that was reviewed", found.as_str())
            }
            FreezeError::DigestInvalid => write!(f, "{code}: not sha256: and 64 hexadecimal digits"),
            FreezeError::SourceDiffers { found } => {
                write!(f, "{code}: the folder has the release with the digest {}, not the reviewed one", found.as_str())
            }
            FreezeError::SourceInvalid(e) => write!(f, "{code}: the {RELEASE_FILE} in the folder: {e}"),
            FreezeError::TooLarge => write!(
                f,
                "{code}: select fewer data sets; between 28000 and 58000 fit in a release, by the length of their IDs"
            ),
            FreezeError::Journal(x) => write!(f, "{code}: {x}"),
            FreezeError::BadEvent(x) => write!(f, "{code}: {x}"),
        }
    }
}

impl std::error::Error for FreezeError {}

impl From<ReleaseError> for FreezeError {
    fn from(e: ReleaseError) -> FreezeError {
        FreezeError::Release(e)
    }
}

/// Whether the pre-release part of `name` says that it is a candidate.
pub fn is_candidate_name(name: &str) -> bool {
    let version = name.strip_prefix(RELEASE_NAME_PREFIX).unwrap_or(name);
    version.split_once('-').is_some_and(|(_, pre)| pre.to_ascii_lowercase().contains("candidate"))
}

/// Names that are the same to a file system that ignores case have the same key.
fn key(name: &str) -> String {
    name.to_ascii_lowercase()
}

// ------------------------------------------------------------------ what is stored

fn source_value(source: &(String, Digest)) -> CValue {
    obj([("name", CValue::Str(source.0.clone())), ("suite_digest", CValue::Str(source.1.as_str().to_owned()))])
}

/// One frozen release, as the journal has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreezeEvent {
    pub release: RdlRelease,
    /// Name and digest of the release directory that the data sets were selected from.
    pub source: (String, Digest),
}

impl FreezeEvent {
    /// `{release, schema, source}`, with the release as in its file.
    pub fn to_value(&self) -> CValue {
        obj([
            ("release", self.release.to_value()),
            ("schema", CValue::Str(FREEZE_SCHEMA.to_owned())),
            ("source", source_value(&self.source)),
        ])
    }

    /// Reads an event back. The release in it is checked like a file, so it has its own digest.
    pub fn from_value(v: &CValue) -> Result<FreezeEvent, FreezeError> {
        let bad = FreezeError::BadEvent;
        let CValue::Obj(o) = v else { return Err(bad("not an object")) };
        if o.get("schema") != Some(&CValue::Str(FREEZE_SCHEMA.to_owned())) {
            return Err(bad("not rdl-freeze/v1"));
        }
        let release = o.get("release").ok_or(bad("no release"))?;
        let bytes = to_canonical_bytes(release).map_err(|_| bad("the release has no canonical form"))?;
        let release = RdlRelease::from_json(&bytes)?;
        let (Some(CValue::Obj(source)), 3) = (o.get("source"), o.len()) else { return Err(bad("members")) };
        let (Some(CValue::Str(name)), Some(CValue::Str(digest)), 2) =
            (source.get("name"), source.get("suite_digest"), source.len())
        else {
            return Err(bad("source"));
        };
        let digest = Digest::parse(digest).map_err(|_| bad("the digest of the source"))?;
        if !release_name_ok(name) || is_candidate_name(release.name()) {
            return Err(bad("the name of the release or of its source"));
        }
        Ok(FreezeEvent { release, source: (name.clone(), digest) })
    }
}

/// The releases a project has frozen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrozenReleases(BTreeMap<String, FreezeEvent>);

impl FrozenReleases {
    /// Adds the next event. A second release with the same name is an error.
    pub fn apply(&mut self, event: FreezeEvent) -> Result<(), FreezeError> {
        match self.0.insert(key(event.release.name()), event) {
            None => Ok(()),
            Some(_) => Err(FreezeError::BadEvent("a release was frozen twice")),
        }
    }

    /// Whether the name is taken.
    pub fn has(&self, name: &str) -> bool {
        self.0.contains_key(&key(name))
    }

    /// The release with exactly this name.
    pub fn get(&self, name: &str) -> Option<&FreezeEvent> {
        self.0.get(&key(name)).filter(|e| e.release.name() == name)
    }
}

// ------------------------------------------------------------------ freezing

/// Commits the event of a freeze. `Err` means that nothing was committed.
pub trait FreezeJournal {
    /// Commits one event.
    fn commit(&mut self, event: &FreezeEvent) -> Result<(), String>;
}

/// What a release is made from.
pub struct FreezeInputs<'a> {
    /// The release directory the call names.
    pub files: &'a dyn ReleaseFiles,
    /// The content of the selection the call names.
    pub selection: Vec<u8>,
    /// The releases of the project.
    pub frozen: &'a FrozenReleases,
    /// The names of the releases that come with the program and the host.
    pub supplied: Vec<String>,
    /// Whether the caller has stopped the command.
    pub cancelled: &'a dyn Fn() -> bool,
}

/// What the command gets.
pub struct FreezeCtx<'a> {
    /// The caller is a person.
    pub human: bool,
    pub inputs: FreezeInputs<'a>,
    /// The journal seam.
    pub journal: &'a mut dyn FreezeJournal,
}

/// Parameters of `rdl.freeze_release@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct FreezeParams {
    #[fid(
        description = "The name, for example rdl-release-1.0.0. It cannot be used again, and it cannot say candidate.",
        min_length = 1,
        max_length = 64
    )]
    pub name: String,
    #[fid(
        description = "The folder of the reviewed release directory, with release.json, records and inputs.",
        path_like
    )]
    pub from: String,
    #[fid(
        description = "The suite digest of the reviewed directory, as on its review sheet. If the folder has another one, nothing is frozen.",
        min_length = 71,
        max_length = 71
    )]
    pub source_digest: String,
    #[fid(
        description = "The suite digest that the release has to get, as on the review sheet. It stands for the name and the selection, so with another one nothing is frozen.",
        min_length = 71,
        max_length = 71
    )]
    pub result_digest: String,
    #[fid(description = "A text file with the IDs of the data sets to freeze, one a line.", path_like, extensions = ["txt"])]
    pub select: String,
}

/// Result of `rdl.freeze_release@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct FreezeResult {
    #[fid(description = "The name of the release.")]
    pub name: String,
    #[fid(description = "The digest that a kernel release names this reference data by.")]
    pub suite_digest: String,
    #[fid(description = "How many data sets it has.")]
    pub count: u32,
    #[fid(description = "The name of the release directory it was selected from.")]
    pub source: String,
    #[fid(description = "The suite digest of that directory.")]
    pub source_digest: String,
}

/// ID and digest of the selected data sets of the directory, each with its record and its points
/// checked. The records are not kept.
fn open_selected(
    ctx: &FreezeInputs<'_>,
    source: &RdlRelease,
    ids: &[String],
) -> Result<BTreeMap<String, Digest>, FreezeError> {
    let read = |path: String, limit| {
        ctx.files.read(&path, limit).map_err(|detail| FreezeError::FileUnreadable { path, detail })
    };
    let members: BTreeMap<&str, &Digest> = source.members().collect();
    let mut selected = BTreeMap::new();
    let mut bytes = 0;
    for id in ids {
        if matches!(parse_id(id), Some((Tier::B, _))) {
            return Err(ReleaseError::BlindNotAllowed { id: id.clone() }.into());
        }
        let digest = members.get(id.as_str()).ok_or_else(|| ReleaseError::DatasetNotFound { id: id.clone() })?;
        bytes += id.len() + MEMBER_BYTES;
        selected.insert(id.clone(), **digest);
    }
    // Before any record is read, because that can take long.
    if bytes > MAX_EVENT_BYTES {
        return Err(FreezeError::TooLarge);
    }
    let mut checked: BTreeSet<Digest> = BTreeSet::new();
    for (id, digest) in &selected {
        if (ctx.cancelled)() {
            return Err(FreezeError::Cancelled);
        }
        let record = source.open_record(id, &read(record_path(digest), MAX_RECORD_BYTES)?)?;
        for input in record.inputs() {
            if checked.insert(input.digest) {
                let points = read(input_path(&input.digest), MAX_POINTS_BYTES)?;
                check_input(input, &points).map_err(|error| FreezeError::Points { id: id.clone(), error })?;
            }
        }
    }
    Ok(selected)
}

#[fid_command(
    id = "rdl.freeze_release",
    major = 1,
    title = "Freeze release",
    description = "A person makes a named release from reviewed reference data. Every record and point file is checked against its digest. The release never changes afterwards and its name cannot be used again. Whoever freezes answers for the data: a release of the program can then be tested against it. It does not change what this program tests itself with.",
    side_effect = W3,
    mcp_projection = RequestOnly,
    determinism = D0,
    idempotency = None,
    fs_effect = ReadRoot,
    undo = NotUndoable,
    preconditions = [],
    effects = [FREEZE_RELEASE],
    algorithms = [],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    human_only = true,
    web = Unavailable,
    web_note = "It reads a folder of reference data on this computer.",
)]
pub fn freeze_release(ctx: &mut FreezeCtx<'_>, params: FreezeParams) -> Result<FreezeResult, FreezeError> {
    if !ctx.human {
        return Err(FreezeError::PrincipalNotHuman);
    }
    let digest = |text: &str| Digest::parse(text).map_err(|_| FreezeError::DigestInvalid);
    let (source, wanted) = (digest(&params.source_digest)?, digest(&params.result_digest)?);
    let event = make_release(&ctx.inputs, &params.name, &source)?;
    if *event.release.suite_digest() != wanted {
        return Err(FreezeError::ResultDiffers { found: *event.release.suite_digest() });
    }
    let count = u32::try_from(event.release.members().len()).map_err(|_| ReleaseError::SelectionTooLarge)?;
    ctx.journal.commit(&event).map_err(FreezeError::Journal)?;
    Ok(FreezeResult {
        name: params.name,
        suite_digest: event.release.suite_digest().as_str().to_owned(),
        count,
        source: event.source.0,
        source_digest: event.source.1.as_str().to_owned(),
    })
}

/// Makes the release `name` of the selected data sets, after every check, and stores nothing. The
/// directory has to be the one with the suite digest `expected`, which is what was reviewed.
pub fn make_release(inputs: &FreezeInputs<'_>, name: &str, expected: &Digest) -> Result<FreezeEvent, FreezeError> {
    if !release_name_ok(name) {
        return Err(ReleaseError::InvalidName.into());
    }
    if is_candidate_name(name) {
        return Err(FreezeError::CandidateName);
    }
    if inputs.frozen.has(name) || inputs.supplied.iter().any(|n| key(n) == key(name)) {
        return Err(FreezeError::ReleaseExists { name: name.to_owned() });
    }
    let ids = parse_selection(&inputs.selection)?;
    let bytes = inputs
        .files
        .read(RELEASE_FILE, MAX_RELEASE_BYTES)
        .map_err(|detail| FreezeError::FileUnreadable { path: RELEASE_FILE.to_owned(), detail })?;
    let source = RdlRelease::from_json(&bytes).map_err(FreezeError::SourceInvalid)?;
    if source.suite_digest() != expected {
        return Err(FreezeError::SourceDiffers { found: *source.suite_digest() });
    }
    if ids.is_empty() {
        return Err(ReleaseError::SelectionEmpty.into());
    }
    let release = RdlRelease::new(name, open_selected(inputs, &source, &ids)?)?;
    Ok(FreezeEvent { release, source: (source.name().to_owned(), *source.suite_digest()) })
}

/// Exact replay: the same files and the releases there were before give the recorded event.
pub fn replay(recorded: &FreezeEvent, inputs: &FreezeInputs<'_>) -> fid_replay::ReplayOutcome {
    use fid_replay::ReplayOutcome::{Divergent, Identical, NotReplayable};
    match make_release(inputs, recorded.release.name(), &recorded.source.1) {
        Ok(event) if event == *recorded => Identical,
        Ok(_) => Divergent,
        Err(_) => NotReplayable,
    }
}

// ------------------------------------------------------------------ reading

/// What stands behind a release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// A person froze it in this project.
    Frozen,
    /// It came with the program or the host. Nobody froze it here.
    Supplied,
    /// Its name says that nobody has approved it.
    Candidate,
}

impl Standing {
    /// The word in the result.
    pub fn as_str(self) -> &'static str {
        match self {
            Standing::Frozen => "frozen",
            Standing::Supplied => "supplied",
            Standing::Candidate => "candidate",
        }
    }
}

/// What `rdl.show_release@1` looks through.
pub struct ShowReleaseCtx<'a> {
    /// The releases of the open project; none without one.
    pub frozen: &'a FrozenReleases,
    /// The release with this name that came with the program or the host, if there is one.
    pub supplied: Option<RdlRelease>,
}

/// Parameters of `rdl.show_release@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct ShowReleaseParams {
    #[fid(description = "The name of the release, for example rdl-release-1.0.0.", min_length = 1, max_length = 64)]
    pub name: String,
}

/// Result of `rdl.show_release@1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowReleaseResult {
    pub release: RdlRelease,
    pub standing: Standing,
    /// For a frozen release, name and digest of the directory it was selected from.
    pub source: Option<(String, Digest)>,
}

impl ShowReleaseResult {
    /// `{release, source, standing}`; the source is `null` unless the release is frozen.
    pub fn to_value(&self) -> CValue {
        obj([
            ("release", self.release.to_value()),
            ("source", self.source.as_ref().map_or(CValue::Null, source_value)),
            ("standing", CValue::Str(self.standing.as_str().to_owned())),
        ])
    }
}

impl FidSchema for ShowReleaseResult {
    fn schema() -> CValue {
        let text = |t: &str| CValue::Str(t.to_owned());
        obj([
            ("description", text("The release file (rdl-release/v1: the ID and digest of each data set, the name and the suite digest) as release, and as standing whether a person froze it in this project (frozen), it came with the program or the host (supplied), or nobody has approved it (candidate). For a frozen one, source has the name and digest of the directory it was selected from.")),
            ("type", text("object")),
        ])
    }
}

#[fid_command(
    id = "rdl.show_release",
    major = 1,
    title = "Show release",
    description = "Shows a release of reference data: the ID and digest of every data set, the digest of the release, and whether a person has frozen it.",
    side_effect = R0,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = Natural,
    fs_effect = None,
    undo = NotUndoable,
    preconditions = [],
    effects = [],
    algorithms = [],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn show_release(ctx: &ShowReleaseCtx<'_>, params: ShowReleaseParams) -> Result<ShowReleaseResult, FreezeError> {
    if let Some(event) = ctx.frozen.get(&params.name) {
        return Ok(ShowReleaseResult {
            release: event.release.clone(),
            standing: Standing::Frozen,
            source: Some(event.source.clone()),
        });
    }
    match &ctx.supplied {
        Some(release) if release.name() == params.name => {
            let candidate = is_candidate_name(&params.name);
            let standing = if candidate { Standing::Candidate } else { Standing::Supplied };
            Ok(ShowReleaseResult { release: release.clone(), standing, source: None })
        }
        _ => Err(FreezeError::ReleaseNotFound { name: params.name }),
    }
}

fid_commands![freeze_release, show_release];
