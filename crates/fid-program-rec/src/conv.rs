//! A range of a journal branch as a draft program (spec node `AUTO.REC.CONV`), and a program file
//! as a draft (decision D-080).
//!
//! [`convert`] is pure: the commands that lead to the branch's head go in, a [`Converted`] comes
//! out. The range runs from `from` to `to`, both included, along that path; an entry that is not
//! on it (another branch, or undone since) is `bad_range`, so the range is one contiguous piece
//! of one branch without undone work.
//!
//! **Kept**: every W1 and W2 entry but those of the `program.*` and `script.*` commands (they
//! write programs, they are no part of an inspection) and of the `journal.*` commands (a run may
//! not manage branches, `fid_run::step_allowed`). Every other entry of the range is listed as
//! skipped with its reason. One `invoke` step per kept entry, in journal order, each argument a
//! literal of the parameters as they were entered.
//!
//! **Step IDs.** A program step ID is a UUIDv7 (`AUTO.PROG.FMT`), so the UUIDv5 the leaf names
//! cannot be one. It is a UUIDv7 with the program ID's timestamp and, as its random bits, the
//! first 10 bytes of SHA-256 over the program ID's bytes and the source entry's hash bytes: as
//! reproducible, and as unlikely to collide.
//!
//! **Elements.** Every identity in a kept command's parameters is linked to the place in the events
//! of the kept command that first showed it (`fid_program::interp::links`), so that a new run uses
//! what it makes itself. An identity with no such place was there before the recording, was made
//! while it was paused, or was chosen by the caller. The program would then work on the recorded
//! part, so the conversion is refused (`foreign_element`) unless the caller lists it as shared.

use crate::draft::{obj, text_of, StepSource, WrittenStep};
use fid_bus::principal::PrincipalRef;
use fid_canon::{digest_bytes, CValue};
use fid_program::interp::links::{fixed_identities, identities, places, Elements, FileLink, Link, MAX_LINKS};
use fid_program::output::{is_part_file, one_file, writes_file};
use fid_program::refs::{asked_names, given_name, is_file, naming, Name};
use fid_program::stage::{is_stage_arg, RecordedStage, STAGE_COMMANDS, VIEW_ONLY};
use fid_program::{Arg, Program, Step, StepKind, Uuid7, FORMAT_VERSION, MAX_STEPS};
use fid_registry::{CommandDef, CommandRef, FsEffect, Manifest};
use fid_types::{Digest, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

/// One command entry, read from the verified journal.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedCommand {
    pub entry: Digest,
    pub principal: PrincipalRef,
    pub command: String,
    pub major: u32,
    pub class: SideEffect,
    /// The parameters as entered.
    pub args: CValue,
    /// The entry's events in order, each `{"body", "type"}`.
    pub events: Vec<CValue>,
}

/// An entry of the range that is no step, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub entry: Digest,
    /// `class`, `program_command` or `branch_command`.
    pub reason: &'static str,
}

/// The result of [`convert`].
#[derive(Debug, Clone, PartialEq)]
pub struct Converted {
    pub program: Program,
    pub steps: Vec<WrittenStep>,
    pub skipped: Vec<Skipped>,
}

/// Why a range has no draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvError {
    /// `bad_range`: the range is not one contiguous piece of the branch's current history.
    BadRange(&'static str),
    /// `command_missing`: the manifest in force has no such command.
    CommandMissing { entry: Digest, command: String },
    /// `range_empty`: no entry of the range is a step.
    RangeEmpty,
    /// `range_too_large`: more steps than a program holds.
    TooLarge,
    /// `bad_entry`: an entry's parameters are no JSON object.
    BadEntry(Digest),
    /// `foreign_element`: these identities are not made by the program and not listed as shared.
    Foreign(BTreeSet<String>),
    /// `foreign_element`: these files are in a folder that a step writes into, and no run can tell
    /// whether that step made them.
    InFolder(BTreeSet<String>),
    /// `not_shareable`: the file of a part, which no other part may use.
    NotShareable(String),
    /// `input_unreadable`: a shared file whose content cannot be fixed in the program.
    Unreadable(String),
    /// `several_stages`: the steps were recorded in more than one stage.
    SeveralStages,
    /// `bad_shared`: no step uses what is listed as shared.
    BadShared(String),
}

impl ConvError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            ConvError::BadRange(_) => "bad_range",
            ConvError::CommandMissing { .. } => "command_missing",
            ConvError::RangeEmpty => "range_empty",
            ConvError::TooLarge => "range_too_large",
            ConvError::BadEntry(_) => "bad_entry",
            ConvError::Foreign(_) | ConvError::InFolder(_) => "foreign_element",
            ConvError::NotShareable(_) => "not_shareable",
            ConvError::Unreadable(_) => "input_unreadable",
            ConvError::SeveralStages => "several_stages",
            ConvError::BadShared(_) => "bad_shared",
        }
    }
}

impl fmt::Display for ConvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            ConvError::BadRange(why) => write!(f, "{code}: {why}"),
            ConvError::CommandMissing { entry, command } => write!(f, "{code}: {command} of entry {}", entry.as_str()),
            ConvError::Foreign(ids) => {
                let shown: Vec<&str> = ids.iter().take(4).map(String::as_str).collect();
                let more = if ids.len() > shown.len() { ", .." } else { "" };
                write!(f, "{code}: the recording does not make {}{more}; list what every run shares", shown.join(", "))
            }
            ConvError::InFolder(files) => {
                let shown: Vec<&str> = files.iter().take(4).map(String::as_str).collect();
                let more = if files.len() > shown.len() { ", .." } else { "" };
                write!(
                    f,
                    "{code}: a step writes into the folder of {}{more}, so a run cannot tell whose file it reads; \
                     record it again with the files of the part in another folder (list a file as shared only if \
                     it is the same for every part)",
                    shown.join(", ")
                )
            }
            ConvError::NotShareable(file) => {
                write!(f, "{code}: {file} is the file of a part; leave it out of shared, and every run names its own")
            }
            ConvError::Unreadable(file) => write!(f, "{code}: the shared file {file} does not read"),
            ConvError::BadShared(id) => write!(f, "{code}: no step uses {id}"),
            ConvError::BadEntry(e) => write!(f, "{code}: {}", e.as_str()),
            ConvError::SeveralStages => write!(f, "{code}: a program is recorded in one stage"),
            ConvError::RangeEmpty | ConvError::TooLarge => f.write_str(code),
        }
    }
}

impl std::error::Error for ConvError {}

/// What the conversion needs to know of the project.
pub struct Project<'a> {
    pub manifest: &'a Manifest,
    /// The stage a project has before one is added.
    pub default_stage: &'a RecordedStage,
    /// Where a file handle leads: two handles of overlapping roots can name one file.
    pub place: &'a dyn Fn(&str) -> Option<PathBuf>,
    /// The digest of the file that a parameter of a command names.
    pub digest: &'a dyn Fn(&CommandDef, &str, &str) -> Option<Digest>,
}

/// The stage in use along a path of commands, from the events that add and switch stages.
struct StageInUse {
    now: RecordedStage,
    labels: BTreeMap<String, String>,
    /// The stages that took the place of an empty default stage, and which.
    adopted: BTreeMap<String, String>,
}

impl StageInUse {
    fn new(default: &RecordedStage) -> StageInUse {
        let labels = BTreeMap::from([(default.id.clone(), default.label.clone())]);
        StageInUse { now: default.clone(), labels, adopted: BTreeMap::new() }
    }

    /// The stage in use, or the one it took the place of.
    fn place(&self) -> String {
        self.adopted.get(&self.now.id).unwrap_or(&self.now.id).clone()
    }

    fn after(&mut self, events: &[CValue]) {
        for e in events {
            let CValue::Obj(e) = e else { continue };
            let (Some(CValue::Str(kind)), Some(CValue::Obj(body))) = (e.get("type"), e.get("body")) else { continue };
            let text = |k: &str| body.get(k).and_then(text_of);
            if let ("StageAdded" | "RunStageOpened", Some(id), Some(label)) = (kind.as_str(), text("id"), text("label"))
            {
                self.labels.insert(id.to_owned(), label.to_owned());
            }
            if let ("StageAdded" | "RunStageOpened", Some(id), Some(old)) = (kind.as_str(), text("id"), text("adopts"))
            {
                self.adopted.insert(id.to_owned(), old.to_owned());
            }
            let active = match kind.as_str() {
                "ActiveStageSet" => text("stage"),
                "RunStageOpened" => text("id"),
                "StageAdded" if body.get("adopts") != Some(&CValue::Null) => text("id"),
                _ => None,
            };
            if let Some(id) = active {
                let label = self.labels.get(id).cloned().unwrap_or_default();
                self.now = RecordedStage { id: id.to_owned(), label };
            }
        }
    }
}

fn skip_reason(c: &RecordedCommand) -> Option<&'static str> {
    let domain = c.command.split('.').next().unwrap_or_default();
    match (c.class, domain) {
        (SideEffect::W1 | SideEffect::W2, "program" | "script") => Some("program_command"),
        (SideEffect::W1 | SideEffect::W2, "journal") => Some("branch_command"),
        // An answer to somebody who asked, on another part.
        (SideEffect::W1 | SideEffect::W2, "request") => Some("request_command"),
        // A run has its own stage. Steps on both sides of a switch are `several_stages`.
        (SideEffect::W1 | SideEffect::W2, _) if STAGE_COMMANDS.contains(&c.command.as_str()) => Some("stage_command"),
        (SideEffect::W1 | SideEffect::W2, _) if VIEW_ONLY.contains(&c.command.as_str()) => Some("view_command"),
        // What a run itself writes, such as a batch's note.
        (SideEffect::W1 | SideEffect::W2, _) if !fid_program::check::run_may_issue(&c.command) => {
            Some("program_command")
        }
        (SideEffect::W1 | SideEffect::W2, _) => None,
        _ => Some("class"),
    }
}

/// The arguments of `c` with the version of the report template that it took if it was given none, since the
/// latest one may be another by the time the program runs. `None` for every other command.
fn with_version(c: &RecordedCommand) -> Option<BTreeMap<String, CValue>> {
    fn taken(v: &CValue) -> Option<String> {
        match v {
            CValue::Obj(o) => match o.get("template") {
                Some(CValue::Obj(template)) => match template.get("version") {
                    Some(CValue::Num(n)) => Some(n.to_string()),
                    Some(CValue::Str(s)) => Some(s.clone()),
                    _ => None,
                },
                _ => o.values().find_map(taken),
            },
            CValue::Arr(items) => items.iter().find_map(taken),
            _ => None,
        }
    }
    let CValue::Obj(args) = &c.args else { return None };
    let open = matches!(args.get("version"), None | Some(CValue::Null));
    if !open || c.command != "report.apply_template" {
        return None;
    }
    let version = c.events.iter().find_map(taken)?;
    let mut args = args.clone();
    args.insert("version".to_owned(), CValue::Str(version));
    Some(args)
}

/// The ID of the step converted from `entry` (module docs).
pub fn step_id(program: Uuid7, entry: &Digest) -> Uuid7 {
    let mut bytes = program.as_bytes().to_vec();
    bytes.extend_from_slice(&entry.to_bytes());
    let hash = digest_bytes(&bytes).0;
    let mut rand = [0u8; 10];
    rand.copy_from_slice(&hash[..10]);
    Uuid7::from_parts(program.unix_ms(), rand)
}

/// Converts the entries from `from` to `to` of `path`, the commands that lead to the branch's
/// head in order, into the draft `program_id` (module docs).
pub fn convert(
    path: &[RecordedCommand],
    (from, to): (&Digest, &Digest),
    title: Option<&str>,
    shared: &[String],
    program_id: Uuid7,
    project: &Project<'_>,
) -> Result<Converted, ConvError> {
    let at = |d: &Digest| path.iter().position(|c| c.entry == *d);
    const OFF: ConvError = ConvError::BadRange("an entry is not on the branch, or was undone");
    let (first, last) = (at(from).ok_or(OFF)?, at(to).ok_or(OFF)?);
    if last < first {
        return Err(ConvError::BadRange("the range ends before it starts"));
    }
    convert_if(path, &|i, _| (first..=last).contains(&i), title, shared, program_id, project)
}

/// [`convert`] for the commands of `path` that `within` picks by place.
pub(crate) fn convert_if(
    path: &[RecordedCommand],
    within: &dyn Fn(usize, &RecordedCommand) -> bool,
    title: Option<&str>,
    shared: &[String],
    program_id: Uuid7,
    project: &Project<'_>,
) -> Result<Converted, ConvError> {
    let manifest = project.manifest;
    // The files kept steps wrote, and the folders they wrote into, each with the last such step.
    let (mut wrote, mut folders): (BTreeMap<PathBuf, (usize, FileLink)>, BTreeMap<PathBuf, usize>) = Default::default();
    // The files that a report export wrote: it has a new name in every run.
    let mut reports: BTreeSet<PathBuf> = BTreeSet::new();
    let mut in_folder = BTreeSet::new();
    let mut elements = Elements { shared: shared.iter().cloned().collect(), ..Elements::default() };
    let mut foreign = BTreeSet::new();
    // Where each identity was first seen: in the events of a kept command, or anywhere else.
    let mut seen: BTreeMap<String, Option<usize>> = BTreeMap::new();
    // The places in the events of a kept command, once a later one needs them.
    let mut placed: BTreeMap<usize, BTreeMap<String, Link>> = BTreeMap::new();
    let (mut names, mut used): (BTreeSet<Name>, BTreeSet<String>) = Default::default();
    let mut stage = StageInUse::new(project.default_stage);
    let mut recorded_in: Option<String> = None;
    let (mut main, mut steps, mut skipped) = (Vec::new(), Vec::new(), Vec::new());
    for (i, c) in path.iter().enumerate() {
        let inside = within(i, c);
        let reason = skip_reason(c);
        let id = step_id(program_id, &c.entry);
        // What a command was given existed before it, or is the caller's own choice.
        let mut given = BTreeSet::new();
        identities(&c.args, &mut given);
        let mut shown = BTreeSet::new();
        c.events.iter().for_each(|e| identities(e, &mut shown));
        let versioned = with_version(c);
        let step = match (inside, reason) {
            (true, None) => {
                let key = CommandRef { id: c.command.clone(), major: c.major };
                let def = manifest.commands.get(&key).ok_or_else(|| ConvError::CommandMissing {
                    entry: c.entry,
                    command: format!("{}@{}", c.command, c.major),
                })?;
                if *recorded_in.get_or_insert_with(|| stage.place()) != stage.place() {
                    return Err(ConvError::SeveralStages);
                }
                let own = Some(&stage.now);
                let CValue::Obj(args) = &c.args else { return Err(ConvError::BadEntry(c.entry)) };
                let args = versioned.as_ref().unwrap_or(args);
                let (mut named, mut fixed) = (BTreeSet::new(), BTreeSet::new());
                // The step gets the digest of its own part from a step before it.
                let mut naming_args = args.clone();
                if (c.command.as_str(), c.major) == (ATTACH, 1) {
                    naming_args.remove("statement");
                }
                let elements_of = naming(def, &naming_args, own);
                identities(&elements_of, &mut named);
                fixed_identities(&elements_of, &mut fixed);
                used.extend(named.intersection(&elements.shared).cloned());
                for n in named.difference(&elements.shared) {
                    let at = seen.get(n).copied().flatten().filter(|_| !fixed.contains(n));
                    let link = at.and_then(|at| {
                        let maker = path.get(at)?;
                        let places = placed
                            .entry(at)
                            .or_insert_with(|| places(&maker.events, step_id(program_id, &maker.entry)));
                        places.get(n).cloned()
                    });
                    match link {
                        Some(link) => {
                            elements.linked.insert(n.clone(), link);
                        }
                        None => {
                            foreign.insert(n.clone());
                        }
                    }
                }
                for name in args.iter().flat_map(|(k, v)| asked_names(&c.command, k, v, own)) {
                    if elements.shared.contains(&name.1) {
                        used.insert(name.1);
                    } else if !names.contains(&name) {
                        foreign.insert(name.1);
                    }
                }
                for (k, v) in args.iter().filter(|(k, _)| is_file(def, k)) {
                    let Some(handle) = text_of(v) else { continue };
                    if elements.shared.contains(handle) {
                        used.insert(handle.to_owned());
                        if is_part_file(&c.command, k) {
                            return Err(ConvError::NotShareable(handle.to_owned()));
                        }
                        if def.fs_effect == FsEffect::ReadRoot && !elements.pins.contains_key(handle) {
                            let digest = (project.digest)(def, k, handle);
                            let digest = digest.ok_or_else(|| ConvError::Unreadable(handle.to_owned()))?;
                            elements.pins.insert(handle.to_owned(), digest);
                        }
                        continue;
                    }
                    let place = (project.place)(handle).unwrap_or_else(|| PathBuf::from(handle));
                    if def.fs_effect == FsEffect::WriteRoot {
                        let link = FileLink { step: id, param: k.clone(), target: handle.to_owned() };
                        if writes_file(def, k) {
                            wrote.insert(place, (i, link));
                        } else if let Some(file) = one_file(def, args) {
                            // The rest of the folder is not this step's.
                            reports.insert((project.place)(&file).unwrap_or_else(|| PathBuf::from(file)));
                        } else {
                            folders.insert(place, i);
                        }
                        continue;
                    }
                    let file = wrote.get(&place);
                    let folder = place.parent().and_then(|p| folders.get(p));
                    match file {
                        // Under another name (a link) the run's file could not be found.
                        Some((_, link)) if last(handle) != last(&link.target) => {
                            foreign.insert(handle.to_owned());
                        }
                        Some((at, link)) if folder.is_none_or(|f| f <= at) => {
                            elements.files.insert(handle.to_owned(), link.clone());
                        }
                        // The files in a folder get other names in every run, so none can be followed.
                        _ if folder.is_some() || reports.contains(&place) => {
                            in_folder.insert(handle.to_owned());
                        }
                        _ => {}
                    }
                }
                if args.iter().any(|(k, v)| is_stage_arg(k) && text_of(v).is_some_and(|v| stage.now.is(v))) {
                    elements.stage = Some(stage.now.clone());
                }
                names.extend(args.iter().filter_map(|(k, v)| given_name(&c.command, k, v)));
                Some(args)
            }
            (true, Some(reason)) => {
                skipped.push(Skipped { entry: c.entry, reason });
                None
            }
            (false, _) => None,
        };
        stage.after(&c.events);
        for g in given {
            seen.entry(g).or_insert(None);
        }
        for m in shown {
            seen.entry(m).or_insert(step.is_some().then_some(i));
        }
        let Some(args) = step else { continue };
        let mut args: BTreeMap<String, Arg> = args.iter().map(|(k, v)| (k.clone(), Arg::Literal(v.clone()))).collect();
        let source = || Some(StepSource { entry: c.entry, principal: c.principal.clone() });
        if (c.command.as_str(), c.major) == (ATTACH, 1) {
            let before = calculated(&mut args, id, program_id, main.len());
            steps.push(WrittenStep { step: before.step_id, source: source() });
            main.push(before);
        }
        let kind = StepKind::Invoke { command: c.command.clone(), major: c.major, args, bind: None };
        main.push(Step { step_id: id, kind });
        steps.push(WrittenStep { step: id, source: source() });
    }
    if main.is_empty() {
        return Err(ConvError::RangeEmpty);
    }
    if main.len() > MAX_STEPS
        || [&elements.linked.len(), &elements.shared.len(), &elements.files.len()].iter().any(|n| **n > MAX_LINKS)
    {
        return Err(ConvError::TooLarge);
    }
    if !foreign.is_empty() {
        return Err(ConvError::Foreign(foreign));
    }
    if !in_folder.is_empty() {
        return Err(ConvError::InFolder(in_folder));
    }
    if let Some(unused) = elements.shared.difference(&used).next() {
        return Err(ConvError::BadShared(unused.clone()));
    }
    let title = title.map_or_else(|| format!("Recorded program ({} steps)", main.len()), str::to_owned);
    let mut meta = BTreeMap::from([("title".to_owned(), CValue::Str(title))]);
    elements.write(&mut meta);
    let program = Program {
        format_version: FORMAT_VERSION,
        program_id,
        meta,
        params: Vec::new(),
        variants: None,
        variables: Vec::new(),
        subroutines: Vec::new(),
        main,
    };
    Ok(Converted { program, steps, skipped })
}

/// Attaches the uncertainty that a command before it calculated and named by its digest.
const ATTACH: &str = "unc.propagate_commit";

/// The step that calculates the uncertainty for `args` of an [`ATTACH`], which then takes the digest from it: the
/// recorded one is that of the recorded part, and the journal has no entry of a command that only calculates.
fn calculated(args: &mut BTreeMap<String, Arg>, attach: Uuid7, program: Uuid7, at: usize) -> Step {
    let compared = matches!(args.get("kind"), Some(Arg::Literal(CValue::Str(k))) if k == "compared");
    let command = if compared { "unc.compare_methods" } else { "unc.propagate_auto" };
    let name = format!("calculated_{at}");
    let given = ["result", "seed"].iter().filter_map(|k| Some(((*k).to_owned(), args.get(*k)?.clone()))).collect();
    args.insert("statement".to_owned(), Arg::Expr(format!("{name}.statement_digest")));
    let own = Digest::from_bytes(fid_canon::digest_bytes(format!("calculated before {attach}").as_bytes()).0);
    let kind = StepKind::Invoke { command: command.to_owned(), major: 1, args: given, bind: Some(name) };
    Step { step_id: step_id(program, &own), kind }
}

/// The name of the file a handle or a path leads to.
fn last(handle: &str) -> Option<&str> {
    handle.rsplit(['/', '\\']).next()
}

impl Skipped {
    pub(crate) fn to_value(&self) -> CValue {
        obj([("entry", CValue::Str(self.entry.as_str().to_owned())), ("reason", CValue::Str(self.reason.to_owned()))])
    }
}
