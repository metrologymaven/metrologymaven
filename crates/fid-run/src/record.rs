//! The run record (REQ-AUTO.RUN.BIND-004): the fields of the project's Run entity, its
//! canonical JSON (RFC 8785, `fid-canon`), its strict reader and its JSON Schema.
//!
//! Wire form, every member always present:
//!
//! ```text
//! {"binding": {<param>: <value>, ...},      the binding as authored (a variant's own binding)
//!  "branch": "<branch>" | null,             the run's journal branch; null until AUTO.RUN.EXEC names it
//!  "inputs": {<param>: {"handle": "<data handle>", "sha256": "sha256:<hex>"}, ...},
//!  "lifecycle_state": "draft" | "registered" | "released" | "deprecated",
//!  "outcome": "pending" | "succeeded" | "failed" | "cancelled",
//!  "override_deprecated": <bool>,           the deprecation override, as requested
//!  "principal": {"id": "<id>", "kind": "<kind>"},
//!  "program_digest": "sha256:<hex>",
//!  "program_id": "<uuidv7>",
//!  "program_version": <n> | null,           null for a draft (no version)
//!  "run_id": "<uuidv7>",
//!  "serial": "<serial>" | null,              the part's serial, as given
//!  "shared_files": {"<handle>": "sha256:<hex>", ...},  the program's files that every run reads
//!  "step_files": {"<handle>": "sha256:<hex>", ...},  the files steps name with a placeholder
//!  "trial": <bool>,                         as requested
//!  "use_recorded_inputs": <bool>,           files of the recording may be read
//!  "variant": "<name>" | null}
//! ```
//!
//! `program_version` and `lifecycle_state` are the lifecycle the run was decided against
//! (REQ-CORE.RPL.RECON.FOLD-008 (d)); see [`crate::ledger`].
//!
//! **The `program.run@1` parameters** of a run are a function of its record ([`run_params`]):
//!
//! ```text
//! {"binding": {..}, "inputs": {<param>: "<handle>", ..}, "override_deprecated": <bool>,
//!  "program": "<uuidv7>", "program_digest": "sha256:..", "serial": "<serial>" | null, "trial": <bool>,
//!  "use_recorded_inputs": <bool>, "variant": "<name>" | null}
//! ```
//!
//! `binding` is the binding the run uses (for a variant run, the variant's binding, which the
//! front end resolves and the handler re-checks), `inputs` every data handle the run reads.
//! `AUTO.RUN.EXEC.CMD` takes exactly this object as its parameters, so the bus's parameters
//! commitment of the entry binds the run to the program, binding, inputs and flags asked for.

use crate::recalc::{Calculated, ALGORITHM_CHANGED};
use fid_bus::principal::{PrincipalId, PrincipalKind, PrincipalRef};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_program::output::is_serial;
use fid_program::{binding_from_value, binding_to_value, Binding, Uuid7};
use fid_program_rec::life::LifeState;
use fid_project::Uuid;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// Members of a record, sorted.
pub const RECORD_KEYS: [&str; 23] = [
    "binding",
    "branch",
    "inputs",
    "last_calculated",
    "lifecycle_state",
    "other_names",
    "outcome",
    "override_deprecated",
    "principal",
    "program_digest",
    "program_id",
    "program_version",
    "run_id",
    "same_files",
    "seen_parts",
    "serial",
    "serial_names",
    "shared_files",
    "step_files",
    "trial",
    "use_recorded_inputs",
    "usual_parts",
    "variant",
];

/// The members that records of older builds do not have: they gave no serial, shared no files that they knew of,
/// and nobody said that recorded files may be read. A record has [`NamesBefore`] and `same_files` only if there is
/// something to say.
const LATER_KEYS: [&str; 10] = [
    "last_calculated",
    "other_names",
    "same_files",
    "seen_parts",
    "serial",
    "serial_names",
    "shared_files",
    "step_files",
    "use_recorded_inputs",
    "usual_parts",
];

/// Most names in one list of [`NamesBefore`].
const MAX_NAMES: usize = 20;

/// What the files of the earlier runs of the program, for the same variant, called their parts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NamesBefore {
    /// A run had its serial there, so that a name can be a serial (`serial_names`).
    pub serials: bool,
    /// The names that most of the runs had: the kind of part (`usual_parts`).
    pub usual: BTreeSet<String>,
    /// Every name that is no serial of a run (`seen_parts`).
    pub seen: BTreeSet<String>,
}

impl NamesBefore {
    /// Of the runs `earlier`, each of which has ended.
    pub(crate) fn of<'a>(earlier: impl Iterator<Item = &'a RunRecord>) -> NamesBefore {
        let runs: Vec<&RunRecord> = earlier.filter(|r| !r.part_names.is_empty()).collect();
        let is_serial = |name: &str| runs.iter().any(|r| r.serial.as_deref().is_some_and(|s| s.trim() == name.trim()));
        let kinds = |r: &RunRecord| -> BTreeSet<String> {
            r.part_names.iter().filter(|name| !is_serial(name)).map(|name| name.trim().to_owned()).collect()
        };
        let fine = || runs.iter().filter(|r| r.notes.iter().all(|n| n.code != OTHER_PART));
        let own =
            |r: &&&RunRecord| r.serial.as_ref().is_some_and(|s| r.part_names.iter().any(|n| n.trim() == s.trim()));
        let few = |names: BTreeSet<String>| names.into_iter().take(MAX_NAMES).collect();
        let named: Vec<BTreeSet<String>> = runs.iter().map(|r| kinds(r)).filter(|names| !names.is_empty()).collect();
        let usual = most(&named, fine().next().is_some());
        let seen = runs.iter().filter(|r| r.serial.is_some()).flat_map(|r| kinds(r)).collect();
        NamesBefore { serials: fine().any(|r| own(&r)), usual: few(usual), seen: few(seen) }
    }

    fn members(&self) -> impl Iterator<Item = (&'static str, CValue)> {
        let list = |names: &BTreeSet<String>| {
            (!names.is_empty()).then(|| CValue::Arr(names.iter().cloned().map(CValue::Str).collect()))
        };
        let serials = self.serials.then_some(CValue::Bool(true));
        [("seen_parts", list(&self.seen)), ("serial_names", serials), ("usual_parts", list(&self.usual))]
            .into_iter()
            .filter_map(|(key, v)| Some((key, v?)))
    }

    fn read(o: &BTreeMap<String, CValue>) -> Result<NamesBefore, RecordError> {
        let list = |key: &'static str| match o.get(key) {
            None => Ok(BTreeSet::new()),
            Some(CValue::Arr(names)) if (1..=MAX_NAMES).contains(&names.len()) => {
                let name = |v: &CValue| if let CValue::Str(s) = v { Some(s.clone()) } else { None };
                names.iter().map(name).collect::<Option<_>>().ok_or(RecordError(key))
            }
            Some(_) => Err(RecordError(key)),
        };
        let serials = match o.get("serial_names") {
            None => false,
            Some(CValue::Bool(b)) => *b,
            Some(_) => return Err(RecordError("serial_names")),
        };
        Ok(NamesBefore { serials, usual: list("usual_parts")?, seen: list("seen_parts")? })
    }
}

/// The names that at least half of the runs had. What was said about a run does not count: after one wrong file,
/// each good one is told to be of another kind. One of two runs is no more usual than the other.
/// A single run counts only if it was `fine`.
fn most(runs: &[BTreeSet<String>], fine: bool) -> BTreeSet<String> {
    let mut count: BTreeMap<&String, usize> = BTreeMap::new();
    runs.iter().flatten().for_each(|name| *count.entry(name).or_default() += 1);
    let usual = |n: usize| (runs.len() == 1 && fine) || (n > 1 && n.saturating_mul(2) >= runs.len());
    count.into_iter().filter(|(_, n)| usual(*n)).map(|(name, _)| name.clone()).collect()
}

/// The code of the note that a file is of another part than the run.
pub const OTHER_PART: &str = "other_part";

/// Most bound inputs one record may name (the family's parameter limit).
pub const MAX_INPUTS: usize = fid_program::family::MAX_PARAMS;

/// A run's outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    /// Prepared, not finished (every record `prepare_run` produces).
    Pending,
    /// Finished without error.
    Succeeded,
    /// Stopped by an error.
    Failed,
    /// Cancelled.
    Cancelled,
}

impl Outcome {
    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Pending => "pending",
            Outcome::Succeeded => "succeeded",
            Outcome::Failed => "failed",
            Outcome::Cancelled => "cancelled",
        }
    }

    /// Reads a wire name.
    pub fn parse(s: &str) -> Option<Outcome> {
        [Outcome::Pending, Outcome::Succeeded, Outcome::Failed, Outcome::Cancelled]
            .into_iter()
            .find(|o| o.as_str() == s)
    }
}

/// The digest of one bound input dataset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputDigest {
    /// The data handle as bound.
    pub handle: String,
    /// SHA-256 of the bytes read through it.
    pub sha256: Digest,
}

/// A file of the run that was in the project before under another serial, or that somebody imported without a
/// run: by mistake one part is then in the results twice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SameFile {
    /// The data handle of this run.
    pub file: String,
    /// The run that read the same bytes; `None` for an import that no run made, such as that of the recorded part.
    pub run: Option<Uuid7>,
    pub serial: Option<String>,
}

impl SameFile {
    fn to_value(&self) -> CValue {
        let run = self.run.map_or(CValue::Null, |r| s(&r.to_string()));
        let of = [("file", s(&self.file)), ("run", run), ("serial", opt_str(&self.serial))];
        CValue::Obj(of.map(|(k, v)| (k.to_owned(), v)).into())
    }

    fn read(v: &CValue) -> Option<SameFile> {
        let CValue::Obj(o) = v else { return None };
        let CValue::Str(file) = o.get("file")? else { return None };
        let text = |k: &str| match o.get(k)? {
            CValue::Null => Some(None),
            CValue::Str(t) => Some(Some(t.clone())),
            _ => None,
        };
        let run = match text("run")? {
            Some(run) => Some(Uuid7::parse(&run)?),
            None => None,
        };
        (o.len() == 3).then_some(SameFile { file: file.clone(), run, serial: text("serial")? })
    }
}

/// Something to know of a run that ended all the same, from its outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// One of [`NOTES`].
    pub code: &'static str,
    /// Untrusted text.
    pub text: String,
}

/// The codes of a [`Note`]: a warning of an import, and a file that names another part than the serial.
pub const NOTES: [&str; 3] = [ALGORITHM_CHANGED, "import_warning", "other_part"];
/// Most notes of one outcome, and the most characters of one.
pub const MAX_NOTES: usize = 50;
pub const MAX_NOTE: usize = 500;

impl Note {
    pub(crate) fn to_value(&self) -> CValue {
        let text: String = self.text.chars().take(MAX_NOTE).collect();
        CValue::Obj([("code", s(self.code)), ("text", s(&text))].map(|(k, v)| (k.to_owned(), v)).into())
    }

    pub(crate) fn read(v: &CValue) -> Option<Note> {
        let CValue::Obj(o) = v else { return None };
        let (CValue::Str(code), CValue::Str(text)) = (o.get("code")?, o.get("text")?) else { return None };
        Some(Note { code: NOTES.into_iter().find(|n| n == code)?, text: text.clone() })
    }
}

/// Why a run failed, as its outcome says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: String,
    /// In words, untrusted text.
    pub text: String,
    /// The step it failed at; `None` if it failed before its first step or at its end.
    pub step: Option<Uuid7>,
}

impl Failure {
    pub(crate) fn said(&self) -> crate::Said {
        crate::Said { code: self.code.clone(), text: self.text.clone(), advice: None }
    }
}

/// The record of one run (module docs). Fields are private: a record comes from
/// [`crate::prepare_run`] or from [`RunRecord::from_value`], and the only change after
/// preparation is naming its branch ([`RunRecord::with_branch`]).
#[derive(Debug, Clone, PartialEq)]
pub struct RunRecord {
    pub(crate) run_id: Uuid7,
    pub(crate) program_id: Uuid7,
    pub(crate) program_version: Option<u32>,
    pub(crate) program_digest: Digest,
    pub(crate) lifecycle_state: LifeState,
    pub(crate) binding: Binding,
    pub(crate) variant: Option<String>,
    pub(crate) inputs: BTreeMap<String, InputDigest>,
    pub(crate) principal: PrincipalRef,
    pub(crate) serial: Option<String>,
    pub(crate) shared_files: BTreeMap<String, Digest>,
    pub(crate) step_files: BTreeMap<String, Digest>,
    pub(crate) same_files: Vec<SameFile>,
    pub(crate) names_before: NamesBefore,
    /// The part is measured again, and the names of its files may be taken: each file that is known before the run
    /// starts, with the name that this run gives it.
    pub(crate) other_names: Option<BTreeMap<String, String>>,
    /// What the runs of the program before this one calculated with ([`crate::recalc`]).
    pub(crate) last_calculated: Option<Calculated>,
    /// What this one calculated with, from its outcome or, before that, from what it noted; no member of the record.
    pub(crate) calculated: Option<Calculated>,
    /// What of that is not as before, in words, from what the run noted before a report; no member of the record.
    pub(crate) changed: Option<String>,
    /// The names of parts and pieces in the results, from its outcome; no member of the record.
    pub(crate) part_names: BTreeSet<String>,
    /// The notes of its outcome; no member of the record.
    pub(crate) notes: Vec<Note>,
    /// The handles that the outcome of the run lists as `unrecorded_files`. They come from there and are no
    /// member of the record.
    pub(crate) unrecorded: BTreeSet<String>,
    /// The last row with an entry in the list of steps that the outcome has ([`crate::steps`]); it is no
    /// member of the record either.
    pub(crate) last_row: Option<CValue>,
    /// Why the run failed, as its outcome says; no member of the record either.
    pub(crate) failure: Option<Failure>,
    /// Why its outcome has no list of steps; no member of the record either.
    pub(crate) steps_missing: Option<String>,
    /// The elements that came from an input ([`crate::inputs`]); `None` if nobody recorded it.
    pub(crate) from_inputs: Option<Vec<crate::inputs::FromInput>>,
    pub(crate) trial: bool,
    pub(crate) use_recorded_inputs: bool,
    pub(crate) override_deprecated: bool,
    pub(crate) branch: Option<String>,
    pub(crate) outcome: Outcome,
}

/// Why a record document was refused (static reason).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordError(pub &'static str);

impl std::fmt::Display for RecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "run record: {}", self.0)
    }
}

impl std::error::Error for RecordError {}

fn s(v: &str) -> CValue {
    CValue::Str(v.to_owned())
}

fn opt_str(v: &Option<String>) -> CValue {
    v.as_deref().map_or(CValue::Null, s)
}

impl RunRecord {
    /// The run ID (UUIDv7).
    pub fn run_id(&self) -> Uuid7 {
        self.run_id
    }
    /// The program ID.
    pub fn program_id(&self) -> Uuid7 {
        self.program_id
    }
    /// The version number, `None` for a draft.
    pub fn program_version(&self) -> Option<u32> {
        self.program_version
    }
    /// SHA-256 of the program's canonical bytes.
    pub fn program_digest(&self) -> Digest {
        self.program_digest
    }
    /// The lifecycle state the run was decided against.
    pub fn lifecycle_state(&self) -> LifeState {
        self.lifecycle_state
    }
    /// The binding as authored (a variant's own binding for a variant run).
    pub fn binding(&self) -> &Binding {
        &self.binding
    }
    /// The variant name, if the run bound a variant.
    pub fn variant(&self) -> Option<&str> {
        self.variant.as_deref()
    }
    /// Digests of the bound input datasets, by parameter name.
    pub fn inputs(&self) -> &BTreeMap<String, InputDigest> {
        &self.inputs
    }
    /// The principal that prepared the run.
    pub fn principal(&self) -> &PrincipalRef {
        &self.principal
    }
    /// The files that steps name with a placeholder, under the names of this run.
    pub fn step_files(&self) -> &BTreeMap<String, Digest> {
        &self.step_files
    }

    /// The files of the run that were in the project before, for another part or without a run.
    pub fn same_files(&self) -> &[SameFile] {
        &self.same_files
    }

    /// The names this run gives its files because their own may be taken, by the name each would have.
    pub fn other_names(&self) -> Option<&BTreeMap<String, String>> {
        self.other_names.as_ref()
    }

    /// What the files of the earlier runs of the program called their parts.
    pub fn names_before(&self) -> &NamesBefore {
        &self.names_before
    }

    /// The notes of the outcome, once the run has ended.
    pub fn notes(&self) -> &[Note] {
        &self.notes
    }

    /// The row of the last step that wrote an entry, once the run has ended.
    pub fn last_row(&self) -> Option<&CValue> {
        self.last_row.as_ref()
    }

    /// The record with what `event`, the last of the run so far, says: the elements that came from an input, and what
    /// the steps calculated with.
    pub fn with_inputs_of(mut self, event: &CValue) -> Result<RunRecord, RecordError> {
        let CValue::Obj(event) = event else { return Err(RecordError("from_inputs")) };
        let read = |rows| crate::inputs::FromInput::rows(rows).ok_or(RecordError("from_inputs"));
        self.from_inputs = event.get("from_inputs").map(read).transpose()?;
        let read = |v| Calculated::read(v).ok_or(RecordError("calculated"));
        self.calculated = event.get("calculated").map(read).transpose()?;
        self.changed = if let Some(CValue::Str(s)) = event.get("changed") { Some(s.clone()) } else { None };
        Ok(self)
    }

    /// What its steps so far calculate otherwise than before, in words, if a report is made in the run.
    pub fn changed(&self) -> Option<&str> {
        self.changed.as_deref()
    }

    /// The elements that steps made from an input of the run; `None` for a run of an older build, which did not
    /// record it, and for one with too many.
    pub fn from_inputs(&self) -> Option<&[crate::inputs::FromInput]> {
        self.from_inputs.as_deref()
    }

    /// Why the outcome does not list the steps, so that the run cannot be compared, if it says so.
    pub fn steps_missing(&self) -> Option<&str> {
        self.steps_missing.as_deref()
    }

    /// Why the run failed. `None` for any other run, and for a failed one of an older build.
    pub fn failure(&self) -> Option<&Failure> {
        self.failure.as_ref()
    }

    /// Whether the run failed because it could not write a file or its journal: the disk was full, the folder closed or
    /// the name taken. That says nothing of the part, so a batch that is resumed measures it again (decision D-125, 15).
    pub fn could_not_write(&self) -> bool {
        const CODES: [&str; 4] =
            ["internal/journal_unavailable", "internal/storage", "policy/would_overwrite", "scratch_copy_failed"];
        let code = self.failure.as_ref().map(|f| f.code.split(": ").next().unwrap_or_default());
        self.outcome == Outcome::Failed && code.is_some_and(|c| CODES.contains(&c))
    }

    /// The files that steps read and that the record does not name, once the run has ended.
    pub fn unrecorded(&self) -> &BTreeSet<String> {
        &self.unrecorded
    }

    /// The files of the program that every run shares, with the digest each had.
    pub fn shared_files(&self) -> &BTreeMap<String, Digest> {
        &self.shared_files
    }

    /// The serial of the part, if the caller gave one ([`fid_program::output`]).
    pub fn serial(&self) -> Option<&str> {
        self.serial.as_deref()
    }
    /// Whether this is a trial run (REQ-005); results of a trial run carry the trial mark.
    pub fn trial(&self) -> bool {
        self.trial
    }
    /// Whether the run may read files of the recording that nobody named (decision D-099).
    pub fn use_recorded_inputs(&self) -> bool {
        self.use_recorded_inputs
    }
    /// Whether a person's deprecation override was applied (REQ-002).
    pub fn override_deprecated(&self) -> bool {
        self.override_deprecated
    }
    /// The run's journal branch, once named.
    pub fn branch(&self) -> Option<&str> {
        self.branch.as_deref()
    }
    /// The outcome.
    pub fn outcome(&self) -> Outcome {
        self.outcome
    }

    /// The same record on journal branch `branch` (named by `AUTO.RUN.EXEC`).
    pub fn with_branch(mut self, branch: &str) -> RunRecord {
        self.branch = Some(branch.to_owned());
        self
    }

    /// The record with the run's final outcome (folded from `project.finalise_run@1`).
    pub(crate) fn with_outcome(mut self, outcome: Outcome) -> RunRecord {
        self.outcome = outcome;
        self
    }

    /// The JSON value (module docs).
    pub fn to_value(&self) -> CValue {
        let inputs = self
            .inputs
            .iter()
            .map(|(k, d)| {
                let mut o = BTreeMap::new();
                o.insert("handle".to_owned(), s(&d.handle));
                o.insert("sha256".to_owned(), s(d.sha256.as_str()));
                (k.clone(), CValue::Obj(o))
            })
            .collect();
        let pairs: [(&str, CValue); 17] = [
            ("binding", binding_to_value(&self.binding)),
            ("branch", opt_str(&self.branch)),
            ("inputs", CValue::Obj(inputs)),
            ("lifecycle_state", s(self.lifecycle_state.as_str())),
            ("outcome", s(self.outcome.as_str())),
            ("override_deprecated", CValue::Bool(self.override_deprecated)),
            ("principal", self.principal.to_value()),
            ("program_digest", s(self.program_digest.as_str())),
            ("program_id", s(&self.program_id.to_string())),
            ("program_version", self.program_version.map_or(CValue::Null, |v| CValue::Num(f64::from(v)))),
            ("run_id", s(&self.run_id.to_string())),
            ("serial", opt_str(&self.serial)),
            ("shared_files", files_value(&self.shared_files)),
            ("step_files", files_value(&self.step_files)),
            ("trial", CValue::Bool(self.trial)),
            ("use_recorded_inputs", CValue::Bool(self.use_recorded_inputs)),
            ("variant", opt_str(&self.variant)),
        ];
        let same = self.same_files.iter().map(SameFile::to_value).collect();
        let same = (!self.same_files.is_empty()).then_some(("same_files", CValue::Arr(same)));
        let last = self.last_calculated.as_ref().map(|c| ("last_calculated", c.to_value()));
        let other = self.other_names.as_ref().map(|names| {
            ("other_names", CValue::Obj(names.iter().map(|(file, name)| (file.clone(), s(name))).collect()))
        });
        let more = same.into_iter().chain(last).chain(other);
        CValue::Obj(
            pairs.into_iter().chain(more).chain(self.names_before.members()).map(|(k, v)| (k.to_owned(), v)).collect(),
        )
    }

    /// The canonical bytes (RFC 8785).
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, RecordError> {
        to_canonical_bytes(&self.to_value()).map_err(|_| RecordError("no canonical form"))
    }

    /// Reads canonical record bytes (strict, as [`RunRecord::from_value`]).
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<RunRecord, RecordError> {
        let v = parse(bytes).map_err(|_| RecordError("not JSON"))?;
        let r = RunRecord::from_value(&v)?;
        if r.to_canonical_bytes()? != bytes {
            return Err(RecordError("not canonical"));
        }
        Ok(r)
    }

    /// Reads a record value strictly: exactly the members of [`RECORD_KEYS`], each of its
    /// type, except that a record of an older build may lack the [`LATER_KEYS`]; a draft has `program_version: null` and nothing else does.
    pub fn from_value(v: &CValue) -> Result<RunRecord, RecordError> {
        let CValue::Obj(o) = v else { return Err(RecordError("not an object")) };
        let there = |k: &&str| o.contains_key(*k) || LATER_KEYS.contains(k);
        if !o.keys().all(|k| RECORD_KEYS.contains(&k.as_str())) || !RECORD_KEYS.iter().all(there) {
            return Err(RecordError("members are not exactly the record's"));
        }
        let get = |k: &str| o.get(k).ok_or(RecordError("missing member"));
        let text = |k: &'static str| match get(k)? {
            CValue::Str(t) => Ok(t.as_str()),
            _ => Err(RecordError(k)),
        };
        let flag = |k: &'static str| match get(k)? {
            CValue::Bool(b) => Ok(*b),
            _ => Err(RecordError(k)),
        };
        let opt_text = |k: &'static str| match get(k)? {
            CValue::Null => Ok(None),
            CValue::Str(t) => Ok(Some(t.clone())),
            _ => Err(RecordError(k)),
        };
        let uuid = |k: &'static str| text(k).and_then(|t| Uuid7::parse(t).ok_or(RecordError(k)));
        let lifecycle_state = LifeState::parse(text("lifecycle_state")?).ok_or(RecordError("lifecycle_state"))?;
        let program_version = match get("program_version")? {
            CValue::Null => None,
            CValue::Num(n) if *n >= 1.0 && *n <= f64::from(u32::MAX) && n.fract() == 0.0 => {
                Some(u32::try_from(*n as u64).map_err(|_| RecordError("program_version"))?)
            }
            _ => return Err(RecordError("program_version")),
        };
        if program_version.is_none() != (lifecycle_state == LifeState::Draft) {
            return Err(RecordError("program_version is null exactly for a draft"));
        }
        let binding = binding_from_value(get("binding")?.clone()).map_err(|_| RecordError("binding"))?;
        let CValue::Obj(ins) = get("inputs")? else { return Err(RecordError("inputs")) };
        if ins.len() > MAX_INPUTS {
            return Err(RecordError("inputs"));
        }
        let mut inputs = BTreeMap::new();
        for (k, d) in ins {
            let CValue::Obj(d) = d else { return Err(RecordError("inputs")) };
            match (d.len(), d.get("handle"), d.get("sha256")) {
                (2, Some(CValue::Str(h)), Some(CValue::Str(sum))) => {
                    let sha256 = Digest::parse(sum).map_err(|_| RecordError("inputs"))?;
                    inputs.insert(k.clone(), InputDigest { handle: h.clone(), sha256 });
                }
                _ => return Err(RecordError("inputs")),
            }
        }
        let CValue::Obj(p) = get("principal")? else { return Err(RecordError("principal")) };
        let principal = match (p.len(), p.get("id"), p.get("kind")) {
            (2, Some(CValue::Str(id)), Some(CValue::Str(kind))) => PrincipalRef {
                kind: PrincipalKind::parse(kind).map_err(|_| RecordError("principal"))?,
                id: PrincipalId::new(id).map_err(|_| RecordError("principal"))?,
            },
            _ => return Err(RecordError("principal")),
        };
        Ok(RunRecord {
            run_id: uuid("run_id")?,
            program_id: uuid("program_id")?,
            program_version,
            program_digest: Digest::parse(text("program_digest")?).map_err(|_| RecordError("program_digest"))?,
            lifecycle_state,
            binding,
            variant: opt_text("variant")?,
            inputs,
            principal,
            serial: match o.get("serial") {
                None | Some(CValue::Null) => None,
                Some(CValue::Str(t)) if is_serial(t) => Some(t.clone()),
                Some(_) => return Err(RecordError("serial")),
            },
            shared_files: read_files(o, "shared_files")?,
            step_files: read_files(o, "step_files")?,
            same_files: match o.get("same_files") {
                None => Vec::new(),
                Some(CValue::Arr(all)) => {
                    all.iter().map(SameFile::read).collect::<Option<_>>().ok_or(RecordError("same_files"))?
                }
                Some(_) => return Err(RecordError("same_files")),
            },
            names_before: NamesBefore::read(o)?,
            other_names: match o.get("other_names") {
                None => None,
                Some(CValue::Obj(names)) => {
                    let one = |(f, n): (&String, &CValue)| {
                        if let CValue::Str(n) = n {
                            Some((f.clone(), n.clone()))
                        } else {
                            None
                        }
                    };
                    Some(names.iter().map(one).collect::<Option<_>>().ok_or(RecordError("other_names"))?)
                }
                Some(_) => return Err(RecordError("other_names")),
            },
            last_calculated: match o.get("last_calculated") {
                None => None,
                Some(v) => Some(Calculated::read(v).ok_or(RecordError("last_calculated"))?),
            },
            calculated: None,
            changed: None,
            part_names: BTreeSet::new(),
            notes: Vec::new(),
            unrecorded: BTreeSet::new(),
            last_row: None,
            failure: None,
            steps_missing: None,
            from_inputs: None,
            trial: flag("trial")?,
            use_recorded_inputs: o.contains_key("use_recorded_inputs") && flag("use_recorded_inputs")?,
            override_deprecated: flag("override_deprecated")?,
            branch: opt_text("branch")?,
            outcome: Outcome::parse(text("outcome")?).ok_or(RecordError("outcome"))?,
        })
    }
}

fn files_value(files: &BTreeMap<String, Digest>) -> CValue {
    CValue::Obj(files.iter().map(|(f, d)| (f.clone(), s(d.as_str()))).collect())
}

/// Handles and their digests under `key`; a record of an older build has none.
fn read_files(o: &BTreeMap<String, CValue>, key: &'static str) -> Result<BTreeMap<String, Digest>, RecordError> {
    let one = |(f, d): (&String, &CValue)| match d {
        CValue::Str(d) => Some((f.clone(), Digest::parse(d).ok()?)),
        _ => None,
    };
    match o.get(key) {
        None => Ok(BTreeMap::new()),
        Some(CValue::Obj(files)) => files.iter().map(one).collect::<Option<_>>().ok_or(RecordError(key)),
        Some(_) => Err(RecordError(key)),
    }
}

/// The `program.run@1` parameters as older builds sent them, without the [`LATER_KEYS`]; `None` for a
/// record that says more than they could.
pub(crate) fn older_params(record: &RunRecord) -> Option<CValue> {
    let plain = record.serial.is_none()
        && !record.use_recorded_inputs
        && record.shared_files.is_empty()
        && record.same_files.is_empty()
        && record.names_before == NamesBefore::default()
        && record.last_calculated.is_none()
        && record.other_names.is_none()
        && record.step_files.is_empty();
    let CValue::Obj(mut params) = run_params(record) else { return None };
    params.retain(|k, _| !LATER_KEYS.contains(&k.as_str()));
    plain.then_some(CValue::Obj(params))
}

/// The `program.run@1` parameters of `record` (module docs).
pub fn run_params(record: &RunRecord) -> CValue {
    let inputs = record.inputs.iter().map(|(k, d)| (k.clone(), s(&d.handle))).collect();
    let pairs: [(&str, CValue); 9] = [
        ("binding", binding_to_value(&record.binding)),
        ("inputs", CValue::Obj(inputs)),
        ("override_deprecated", CValue::Bool(record.override_deprecated)),
        ("program", s(&record.program_id.to_string())),
        ("program_digest", s(record.program_digest.as_str())),
        ("serial", opt_str(&record.serial)),
        ("trial", CValue::Bool(record.trial)),
        ("use_recorded_inputs", CValue::Bool(record.use_recorded_inputs)),
        ("variant", opt_str(&record.variant)),
    ];
    let other = record.other_names.as_ref().map(|_| ("other_names", CValue::Bool(true)));
    CValue::Obj(pairs.into_iter().chain(other).map(|(k, v)| (k.to_owned(), v)).collect())
}

/// The journal branch of run `run_id`: exactly `run/<run_id>`.
pub fn run_branch(run_id: Uuid7) -> String {
    format!("run/{run_id}")
}

/// The ID of the stage of run `run_id`: the UUIDv5 of the project's namespace and the run ID, so no
/// clock is read.
pub fn run_stage(namespace: Uuid, run_id: Uuid7) -> String {
    let name = format!(r#"{{"kind":"program.run_stage","run":"{run_id}"}}"#);
    fid_project::uuid_v5(&namespace, name.as_bytes()).to_string()
}

/// The JSON Schema (2020-12) of a record: the Run entity's fields (module docs).
pub const RECORD_SCHEMA: &str = r#"{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "Run record (AUTO.RUN.BIND)",
  "type": "object",
  "additionalProperties": false,
  "required": ["binding", "branch", "inputs", "lifecycle_state", "outcome", "override_deprecated", "principal",
               "program_digest", "program_id", "program_version", "run_id", "trial", "variant"],
  "properties": {
    "binding": {"type": "object"},
    "branch": {"type": ["string", "null"], "minLength": 1},
    "inputs": {
      "type": "object",
      "additionalProperties": {
        "type": "object",
        "additionalProperties": false,
        "required": ["handle", "sha256"],
        "properties": {
          "handle": {"type": "string", "minLength": 1, "maxLength": 4096},
          "sha256": {"type": "string", "pattern": "^sha256:[0-9a-f]{64}$"}
        }
      }
    },
    "lifecycle_state": {"enum": ["draft", "registered", "released", "deprecated"]},
    "outcome": {"enum": ["pending", "succeeded", "failed", "cancelled"]},
    "override_deprecated": {"type": "boolean"},
    "principal": {
      "type": "object",
      "additionalProperties": false,
      "required": ["id", "kind"],
      "properties": {
        "id": {"type": "string", "minLength": 1},
        "kind": {"enum": ["human", "agent", "script", "service", "device", "system"]}
      }
    },
    "program_digest": {"type": "string", "pattern": "^sha256:[0-9a-f]{64}$"},
    "program_id": {"type": "string", "pattern": "^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$"},
    "program_version": {"type": ["integer", "null"], "minimum": 1, "maximum": 4294967295},
    "run_id": {"type": "string", "pattern": "^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$"},
    "shared_files": {"type": "object", "additionalProperties": {"type": "string", "pattern": "^sha256:[0-9a-f]{64}$"}},
    "step_files": {"type": "object", "additionalProperties": {"type": "string", "pattern": "^sha256:[0-9a-f]{64}$"}},
    "serial": {"type": ["string", "null"], "pattern": "^[A-Za-z0-9]([A-Za-z0-9._-]{0,62}[A-Za-z0-9])?$"},
    "same_files": {
      "type": "array",
      "minItems": 1,
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["file", "run", "serial"],
        "properties": {
          "file": {"type": "string", "minLength": 1},
          "run": {"type": ["string", "null"]},
          "serial": {"type": ["string", "null"]}
        }
      }
    },
    "other_names": {"type": "object", "additionalProperties": {"type": "string"}},
    "last_calculated": {
      "type": "object",
      "additionalProperties": false,
      "required": ["steps"],
      "properties": {
        "older": {"type": "array", "maxItems": 100000, "items": {"type": "string"}},
        "steps": {
          "type": "array",
          "maxItems": 100000,
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["algorithms", "steps", "unnamed"],
            "properties": {
              "algorithms": {"type": "array", "maxItems": 1000, "items": {"type": "string"}},
              "fid": {"type": "string", "pattern": "^sha256:[0-9a-f]{64}$"},
              "steps": {"type": "array", "minItems": 1, "maxItems": 100000, "items": {"type": "string"}},
              "unnamed": {"type": "boolean"}
            }
          }
        }
      }
    },
    "seen_parts": {"type": "array", "minItems": 1, "maxItems": 20, "uniqueItems": true, "items": {"type": "string"}},
    "serial_names": {"type": "boolean"},
    "usual_parts": {"type": "array", "minItems": 1, "maxItems": 20, "uniqueItems": true, "items": {"type": "string"}},
    "trial": {"type": "boolean"},
    "use_recorded_inputs": {"type": "boolean"},
    "variant": {"type": ["string", "null"], "minLength": 1, "maxLength": 64}
  }
}"#;

/// [`RECORD_SCHEMA`] as a value.
pub fn record_schema() -> Result<CValue, RecordError> {
    parse(RECORD_SCHEMA.as_bytes()).map_err(|_| RecordError("schema is not JSON"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only what says nothing of the part leaves its row open. The code is the one that the outcome of a run has.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_run_that_could_not_write_says_so_by_its_code() {
        let expected = parse(include_bytes!("../../../fixtures/auto/run/bind/expected.json")).unwrap();
        let CValue::Obj(expected) = expected else { unreachable!() };
        let CValue::Str(record) = &expected["ac1_record"] else { unreachable!() };
        let record = RunRecord::from_canonical_bytes(record.as_bytes()).unwrap();
        let failed = |code: &str, outcome: Outcome| {
            let mut run = record.clone().with_outcome(outcome);
            run.failure = Some(Failure { code: code.to_owned(), text: String::new(), step: None });
            run.could_not_write()
        };
        let written = ["internal/storage", "policy/would_overwrite", "scratch_copy_failed", "internal/storage: io"];
        for code in written.into_iter().chain(["internal/journal_unavailable"]) {
            assert!(failed(code, Outcome::Failed), "{code}");
            assert!(!failed(code, Outcome::Succeeded), "{code}");
        }
        for code in ["validation/schema", "input_changed", "precondition/false: output_unusable", "internal/other"] {
            assert!(!failed(code, Outcome::Failed), "{code}");
        }
        assert!(!record.with_outcome(Outcome::Failed).could_not_write());
    }

    #[test]
    fn the_usual_name_is_that_of_most_runs() {
        let usual = |runs: &[&str]| {
            let runs: Vec<_> = runs.iter().map(|r| r.split(' ').map(str::to_owned).collect()).collect();
            most(&runs, true).into_iter().collect::<Vec<_>>().join(" ")
        };
        assert_eq!(usual(&[]), "");
        assert_eq!(usual(&["HOUSING"]), "HOUSING");
        assert!(most(&[BTreeSet::from(["HOUSING".to_owned()])], false).is_empty());
        assert_eq!(usual(&["HOUSING", "BRACKET"]), "");
        // One wrong file at the start is soon outvoted.
        assert_eq!(usual(&["HOUSING", "BRACKET", "BRACKET"]), "BRACKET");
        assert_eq!(usual(&["BRACKET 1", "BRACKET 2", "BRACKET 3"]), "BRACKET");
        // Names that change with every part are no kind, also if one part was measured twice.
        assert_eq!(usual(&["1", "2", "3"]), "");
        assert_eq!(usual(&["1", "1", "2", "3", "4"]), "");
    }
}
