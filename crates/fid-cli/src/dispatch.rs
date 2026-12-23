//! Registry command dispatch onto the bus. Spec node `AUTO.CLI.DISPATCH`.
//!
//! The step between "the tree resolved `fid <domain> <verb-object>` to a command major" and
//! "the envelope is printed":
//!
//! 1. **Visibility** ([`visible`], [`visible_view`], [`resolve_visible`]): lifecycle `hidden`
//!    and `removed` majors, and root-configuration commands for every principal but `human`,
//!    are absent. The argv is resolved again by the tree's own [`resolve_args`] over the
//!    filtered view, so a path without `--major` takes its newest visible major and a miss is
//!    built by the same function as a real miss (D-035, extended to every CLI caller).
//! 2. The [`Gate`] class and dry-run checks (`AUTO.CLI.GATE`).
//! 3. The [`FlagTable`] of the major: one flag per top-level params-schema property, values
//!    parsed by the [`ArgParser`] (`AUTO.CLI.ARGS`), object properties read as one bounded
//!    JSON value, array properties appended per occurrence, `--params` merged under the flags.
//! 4. The [`Gate`] raw-path check, then the required check.
//! 5. One invocation through the `AUTO.SURF.JOBS` [`Tracker`] over the [`TargetTransport`];
//!    the final envelope goes unchanged to `AUTO.CLI.OUT` ([`Output::finish`]), except that a
//!    failure the bus raised as `hidden_command`, or `not_found` with reason `unknown_command`,
//!    `unknown_major` or `removed_major`, becomes the step-1 refusal.
//!
//! **Seams.** `AUTO.CLI.ARGS` is [`crate::args`] and `AUTO.CLI.GATE` is [`crate::gate`].
//! [`crate::target`] opens the target and hands its [`TargetTransport`] to [`deliver`].
//! `AUTO.CLI.JOB` and `AUTO.CLI.TARGET.APP` are not built yet. Each piece is a trait here
//! ([`ArgParser`], [`Gate`], [`ProgressSubscriber`], [`TargetTransport`]); the leaf's Open
//! questions list what remains.
//!
//! **Identity.** The principal kind is the one the session holds, as reported by the
//! [`TargetTransport`] (the bus derives it from the channel, CORE.BUS.PRIN). Nothing in the
//! argv or the parameter document can set it, and DISPATCH puts no principal, actor,
//! on-behalf-of or session field anywhere (REQ-009). The visibility filter is a convenience,
//! not a security control: the bus enforces, and DISPATCH never relaxes a bus refusal.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Write;
use std::time::Duration;

use fid_canon::CValue;
use fid_surface::jobs::{
    BusEvent, BusRequest, BusTransport, KeySource, MonotonicClock, ProgressSubscriber, SendError, State, Tracker, Uuid,
};
use fid_surface::roots::PrincipalKind;
use fid_surface::{Envelope, ErrorCode, JsonTypes};
use fid_types::CommandId;

use crate::args::{read_json, Fault};
use crate::exit::ExitCode;
use crate::output::Output;
use crate::show::{given, is_trial, next_step, takes, People};
use crate::tree::{nearest_match, resolve_args, CliCommand, CliMajor, CliParam, CliTree, ResolveOutcome};

/// Flags every major shares (REQ-003). A property whose flag would equal one has no flag and is
/// given through `--params`.
pub const RESERVED_FLAGS: [&str; 12] = [
    "--json",
    "--dry-run",
    "--major",
    "--help",
    "--params",
    "--project",
    "--app",
    "--confirm-human",
    "--damaged",
    "--version",
    "--si",
    "--show-ids",
];

/// Reserved flags that take a value.
const VALUE_FLAGS: [&str; 2] = ["--params", "--project"];

/// Size limit of one object-valued flag (REQ-007, the limit of REQ-AUTO.CLI.ARGS-004).
pub const MAX_OBJECT_BYTES: usize = 1024 * 1024;
/// Depth limit of one object-valued flag.
pub const MAX_OBJECT_DEPTH: usize = 32;

/// Field names that carry identity. A `--params` document may not set one that is not a
/// property of the major's schema (REQ-009: the principal comes only from the session).
pub const IDENTITY_FIELDS: [&str; 4] = ["actor", "on_behalf_of", "principal", "session"];

/// Lifecycle states whose majors are absent (REQ-010).
const ABSENT_STATES: [&str; 2] = ["hidden", "removed"];

/// Bus failures that DISPATCH replaces by the absent-major refusal (REQ-012), as
/// (`bus_code`, `bus_reason`) in the envelope's error details; `None` matches any reason.
const ABSENT_BUS_ERRORS: [(&str, Option<&str>); 4] = [
    ("hidden_command", None),
    ("not_found", Some("unknown_command")),
    ("not_found", Some("unknown_major")),
    ("not_found", Some("removed_major")),
];

// ------------------------------------------------------------------ visibility

/// REQ-010: whether `major` is visible to a session whose principal kind is `kind`.
pub fn visible(major: &CliMajor, kind: PrincipalKind) -> bool {
    let live = !major.lifecycle.as_deref().is_some_and(|s| ABSENT_STATES.contains(&s));
    live && (!major.root_config || kind == PrincipalKind::Human)
}

/// The tree without the majors absent for `kind`; commands and domains left with nothing are
/// dropped, so the view is exactly the tree a manifest without those majors would give.
pub fn visible_view(tree: &CliTree, kind: PrincipalKind) -> CliTree {
    filter_tree(tree, |_, m| visible(m, kind))
}

fn filter_tree(tree: &CliTree, keep: impl Fn(&CliCommand, &CliMajor) -> bool) -> CliTree {
    let mut domains = BTreeMap::new();
    for (domain, cmds) in &tree.domains {
        let mut kept = Vec::new();
        for cmd in cmds {
            let majors: Vec<CliMajor> = cmd.majors.iter().filter(|m| keep(cmd, m)).cloned().collect();
            if !majors.is_empty() {
                kept.push(CliCommand { path: cmd.path.clone(), command_id: cmd.command_id.clone(), majors });
            }
        }
        if !kept.is_empty() {
            domains.insert(domain.clone(), kept);
        }
    }
    CliTree {
        schema: tree.schema.clone(),
        manifest_digest: tree.manifest_digest,
        domains,
        results: tree.results.clone(),
        refs: tree.refs.clone(),
        params: tree.params.clone(),
        units: tree.units,
        terminal: tree.terminal,
        not_available: tree.not_available.clone(),
    }
}

/// REQ-011: resolves `args` as against a tree without the majors absent for `kind`.
///
/// The root listing, domain listings, `--version` and host subcommands are resolved over the
/// full tree (their filtering is `AUTO.CLI.TREE`'s, see the leaf's Open questions); every
/// command path, `--major` and command help is resolved over [`visible_view`]. Returns the
/// outcome and the tree to render it with.
pub fn resolve_visible(tree: &CliTree, kind: PrincipalKind, args: &[String]) -> (ResolveOutcome, CliTree) {
    let full = resolve_args(tree, args);
    match full {
        ResolveOutcome::Version
        | ResolveOutcome::RootHelp { .. }
        | ResolveOutcome::DomainHelp { .. }
        | ResolveOutcome::HostSubcommand { .. } => (full, tree.clone()),
        ResolveOutcome::CommandHelp { .. } | ResolveOutcome::Invoke { .. } | ResolveOutcome::UsageError { .. } => {
            let view = visible_view(tree, kind);
            (resolve_args(&view, args), view)
        }
    }
}

/// The refusal REQ-012 puts in place of a bus answer that `id` is hidden or unknown: `args`
/// resolved over `view` without `id`. If that still resolves to a command (another visible
/// major of the same path), the whole command is left out, so the answer is a refusal and
/// nothing is sent a second time.
fn absent_refusal(view: &CliTree, id: &CommandId, args: &[String]) -> (ResolveOutcome, CliTree) {
    let without = filter_tree(view, |_, m| m.command_id != *id);
    let outcome = resolve_args(&without, args);
    if matches!(outcome, ResolveOutcome::UsageError { .. }) {
        return (outcome, without);
    }
    let name = id.name();
    let without = filter_tree(view, |c, _| c.command_id != name);
    (resolve_args(&without, args), without)
}

// ------------------------------------------------------------------ flag table

/// One flag of a major (REQ-002).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlagSpec {
    /// The params-schema property name.
    pub property: String,
    /// The JSON types the property may have.
    pub accepts: JsonTypes,
    /// Listed in the schema's `required`.
    pub required: bool,
    /// Declares `x-quantity`.
    pub quantity: bool,
}

impl FlagSpec {
    /// Repeats append one element each (REQ-004).
    pub fn is_array(&self) -> bool {
        self.accepts.without_null().names() == ["array"]
    }

    /// The value is one bounded JSON object (REQ-007).
    pub fn is_object(&self) -> bool {
        !self.quantity && self.accepts.without_null().names() == ["object"]
    }
}

/// The flags of one major, keyed by flag (`--` plus the property, `_` replaced by `-`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlagTable {
    pub major: CommandId,
    pub flags: BTreeMap<String, FlagSpec>,
    /// The required properties that have no flag ([`has_flag`]).
    pub required_params_only: Vec<String>,
}

/// REQ-003: the flags of two properties of one major are equal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlagCollision {
    pub major: CommandId,
    pub property: String,
    pub flag: String,
    /// The other property it collides with.
    pub with: String,
}

impl FlagCollision {
    pub fn code(&self) -> &'static str {
        "flag_collision"
    }
}

impl fmt::Display for FlagCollision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "flag_collision: {} property {:?} derives flag `{}`, which collides with {}",
            self.major.as_str(),
            self.property,
            self.flag,
            self.with
        )
    }
}

impl std::error::Error for FlagCollision {}

/// The flag of a property (REQ-002).
pub fn flag_of(property: &str) -> String {
    format!("--{}", property.replace('_', "-"))
}

/// Whether a property has a flag of its own. One whose flag would be a reserved flag has none: the
/// reserved flag keeps its one meaning for every command (REQ-015).
pub fn has_flag(property: &str) -> bool {
    !RESERVED_FLAGS.contains(&flag_of(property).as_str())
}

/// What to add to a refusal of `args` for `major`: a parameter named like a shared flag that was
/// given is probably what was meant, unless `params` sets it (REQ-018). Empty if there is none.
pub(crate) fn params_only_hint(major: &CliMajor, args: &[String], params: &CValue) -> String {
    let given = |name: &str| matches!(params, CValue::Obj(o) if o.contains_key(name));
    let flags: Vec<&str> = args.iter().map(|a| a.split_once('=').map_or(a.as_str(), |(flag, _)| flag)).collect();
    let unset = |p: &&CliParam| !has_flag(&p.name) && !given(&p.name);
    let meant = major.params.iter().find(|p| unset(p) && flags.contains(&flag_of(&p.name).as_str()));
    meant.map_or_else(String::new, |p| params_only(&p.name))
}

/// `params_only_hint` for the parameter `name`.
pub(crate) fn params_only(name: &str) -> String {
    format!("; the parameter `{name}` is given through `--params`")
}

/// `envelope` with `hint` at the end of its message.
pub(crate) fn hinted(mut envelope: Envelope, hint: &str) -> Envelope {
    if let Some(error) = envelope.error.as_mut() {
        error.message.push_str(hint);
    }
    envelope
}

impl FlagTable {
    /// Builds the table of `major`, failing on the first collision in property order.
    pub fn build(major: &CliMajor) -> Result<FlagTable, FlagCollision> {
        let mut flags: BTreeMap<String, FlagSpec> = BTreeMap::new();
        let mut required_params_only = Vec::new();
        for p in &major.params {
            if !has_flag(&p.name) {
                if p.required {
                    required_params_only.push(p.name.clone());
                }
                continue;
            }
            let flag = flag_of(&p.name);
            if let Some(other) = flags.get(&flag) {
                return Err(FlagCollision {
                    major: major.command_id.clone(),
                    property: p.name.clone(),
                    with: format!("property {:?}", other.property),
                    flag,
                });
            }
            let spec = FlagSpec {
                property: p.name.clone(),
                accepts: p.accepts,
                required: p.required,
                quantity: p.quantity_kind.is_some(),
            };
            flags.insert(flag, spec);
        }
        Ok(FlagTable { major: major.command_id.clone(), flags, required_params_only })
    }
}

/// AC-6: builds the flag table of every major in `tree`; returns every collision.
pub fn check_tree_flags(tree: &CliTree) -> Result<(), Vec<FlagCollision>> {
    let errors: Vec<FlagCollision> = tree
        .domains
        .values()
        .flatten()
        .flat_map(|c| c.majors.iter())
        .filter_map(|m| FlagTable::build(m).err())
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

// ------------------------------------------------------------------ seams

/// `AUTO.CLI.ARGS`: parsing one value token and reading the `--params` document. A refusal
/// is a `failed` envelope (for example `usage_error` naming the parameter).
pub trait ArgParser {
    /// Parses one value token of `param` into its typed JSON value. For an array property it
    /// is called once per occurrence and returns one element.
    fn parse_value(&self, param: &CliParam, raw: &str) -> Result<CValue, Box<Envelope>>;
    /// One ordinary occurrence is one element. Explicitly annotated
    /// arrays may accept a list or a bounded input document instead.
    fn array_items(&mut self, param: &CliParam, raw: &str) -> Result<Vec<CValue>, Box<Envelope>> {
        self.parse_value(param, raw).map(|item| vec![item])
    }
    /// Reads the `--params` document named by `source` (`-` is stdin) as an object keyed by
    /// property name, with the bounded reader of REQ-AUTO.CLI.ARGS-004.
    fn read_params(&mut self, source: &str) -> Result<BTreeMap<String, CValue>, Box<Envelope>>;
    /// Reads the approved JSON file that `source` names, for a parameter that may name one.
    fn read_file(&mut self, source: &str) -> Result<CValue, Box<Envelope>> {
        self.read_params(source).map(CValue::Obj)
    }
}

/// `AUTO.CLI.GATE`: the class, dry-run and raw-path checks. A refusal is a `failed` envelope.
pub trait Gate {
    /// Class (M1, S1, A0) and dry-run checks, before any flag is mapped.
    fn class_and_dry_run(&self, major: &CliMajor, dry_run: bool) -> Result<(), Box<Envelope>>;
    /// The raw-path check (`AUTO.SURF.ROOTS`) on the assembled parameter document.
    fn raw_paths(&self, kind: PrincipalKind, major: &CliMajor, params: &CValue) -> Result<(), Box<Envelope>>;
}

/// Which target the invocation goes to (`AUTO.CLI.TARGET.SELECT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    /// In-process session over a project (`AUTO.CLI.TARGET.HEADLESS`).
    Headless,
    /// The running app, over the control channel (`AUTO.CLI.TARGET.APP`).
    App,
    /// A project-free command with no target.
    None,
}

/// The kind of channel a transport sends on (CORE.BUS.PRIN).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelKind {
    Cli,
    Control,
}

/// The channel a transport sends on: what the bus authenticates and derives the principal
/// from. DISPATCH reads it; it never writes any of it into a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    pub kind: ChannelKind,
    /// The authenticated identity subject (the operating-system user on a `cli` channel).
    pub identity: String,
    /// The session key, alive for the process.
    pub session: String,
}

/// A transport chosen by `AUTO.CLI.TARGET.SELECT`, as DISPATCH needs it.
pub trait TargetTransport: BusTransport {
    fn kind(&self) -> TargetKind;
    /// The channel the transport sends on.
    fn channel(&self) -> Channel;
    /// The principal kind the session holds, as the bus derived it from the channel (`script`
    /// unless a `--confirm-human` upgrade succeeded). Never taken from argv or parameters.
    fn principal_kind(&self) -> PrincipalKind;
    /// What the user has to know about the target and no answer says, each once: for example that the
    /// lock of a program that crashed was taken over. It is shown as a warning.
    fn take_warnings(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// What to add to a refusal.
    fn advice(&self) -> Advice {
        Advice::default()
    }
    /// Called while the tracker waits and no event is pending.
    fn idle(&mut self) {
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// What a refusal does not know and a person needs: it belongs to the computer, not to the command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Advice {
    /// The approved folders as they are typed, with what they are for. `None` if that is not known here.
    pub folders: Option<Vec<String>>,
    /// Whether this program can ask a person to confirm.
    pub asks_a_person: bool,
}

const NOBODY_ASKS: &str = "This version of fid cannot ask a person at the command line yet, so the command does not \
                           run from here; nothing was run";

impl Advice {
    /// The refusal `env` with what to do about it (REQ-AUTO.CLI.OUT-012).
    pub(crate) fn on(&self, mut env: Envelope) -> Envelope {
        let Some(error) = env.error.as_mut() else { return env };
        let said = |key: &str| match &error.details {
            Some(CValue::Obj(d)) => {
                d.get(key).and_then(|v| if let CValue::Str(s) = v { Some(s.as_str()) } else { None })
            }
            _ => None,
        };
        let person = matches!(said("bus_reason"), Some("human_only" | "class_forbidden"));
        let more = match error.code {
            ErrorCode::RawPathRefused => match self.folders.as_deref() {
                Some([]) => " No folder is approved yet; docs/cli/first-project.md says how.".to_string(),
                Some(all) => format!(" Approved folders: {}.", all.join(", ")),
                None => String::new(),
            },
            ErrorCode::PolicyRefused if person && self.asks_a_person => {
                ". Run it again with --confirm-human; the system then asks you".to_string()
            }
            ErrorCode::PolicyRefused if person && !self.asks_a_person => format!(". {NOBODY_ASKS}"),
            // The reason is one for programs: there is nothing that could have asked.
            ErrorCode::PolicyRefused
                if said("cli_error") == Some("human_confirmation_failed")
                    && !self.asks_a_person
                    && error.message.contains("no_presence_provider") =>
            {
                error.message = format!("human_confirmation_failed: {NOBODY_ASKS}");
                return env;
            }
            _ => return env,
        };
        error.message.push_str(&more);
        env
    }
}

/// Lends a `&mut dyn TargetTransport` to the tracker, which owns its transport.
struct Lend<'t>(&'t mut dyn TargetTransport);

impl BusTransport for Lend<'_> {
    fn send(&mut self, request: &BusRequest) -> Result<(), SendError> {
        self.0.send(request)
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.0.recv()
    }
}

// ------------------------------------------------------------------ pre-send

/// The reserved flags found after the command path. `--major` and `--help` are consumed by
/// the tree; `--project`, `--app`, `--damaged` and `--confirm-human` are for `AUTO.CLI.TARGET.SELECT`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReservedFlags {
    pub json: bool,
    pub dry_run: bool,
    pub params: Option<String>,
    pub project: Option<String>,
    pub app: bool,
    pub confirm_human: bool,
    /// Read what is left of a damaged project.
    pub damaged: bool,
    pub version: bool,
    /// SI in the readable output ([`crate::units`]).
    pub si: bool,
    /// IDs in the tables of the readable output ([`crate::show`]).
    pub ids: bool,
    /// The parameters that were typed, and not given in a JSON document.
    pub typed: BTreeSet<String>,
    /// The parameters whose values a file gave, in the units of the schema.
    pub read: BTreeSet<String>,
}

/// What the pre-send steps hand to the tracker (Design: `Invocation`).
#[derive(Debug, Clone, PartialEq)]
pub struct Invocation {
    pub command_id: CommandId,
    /// One JSON object keyed by property name: only the values given, no defaults (REQ-006).
    pub params: CValue,
    pub dry_run: bool,
}

/// The result of the pre-send steps.
#[derive(Debug)]
pub enum Prepared {
    /// Every step passed.
    Send { invocation: Invocation, reserved: ReservedFlags, json: bool, view: CliTree },
    /// Not a command invocation (help, version, ...) or the absent-major refusal: render it.
    Render { outcome: ResolveOutcome, tree: CliTree },
    /// A pre-send step refused; nothing may be sent.
    Refused { envelope: Envelope, json: bool },
}

fn usage(id: &CommandId, msg: String) -> Envelope {
    Envelope::failed(id.as_str(), ErrorCode::UsageError, &msg, None)
}

fn usage_box(id: &CommandId, msg: String) -> Box<Envelope> {
    Box::new(usage(id, msg))
}

pub(crate) fn usage_detail(id: &str, cli_error: &str, msg: String) -> Box<Envelope> {
    let details = CValue::Obj(BTreeMap::from([("cli_error".to_string(), CValue::Str(cli_error.to_string()))]));
    Box::new(Envelope::failed(id, ErrorCode::UsageError, &format!("{cli_error}: {msg}"), Some(details)))
}

/// A refusal of the [`ArgParser`], which does not know the command, as an answer to `id`.
fn answering(id: &CommandId, mut refusal: Box<Envelope>) -> Box<Envelope> {
    refusal.command_id = id.as_str().to_string();
    refusal
}

/// REQ-007: one object value with the bounded reader.
fn read_object(id: &CommandId, flag: &str, raw: &str) -> Result<CValue, Box<Envelope>> {
    match read_json(raw.as_bytes()) {
        Ok(v @ CValue::Obj(_)) => Ok(v),
        Ok(_) => Err(Fault::Parse("must be a JSON object".to_string()).refusal(id.as_str(), flag)),
        Err(fault) => Err(fault.refusal(id.as_str(), flag)),
    }
}

/// Splits `rest` (the argv after the command path, without `--major` and `--help`) into
/// reserved flags and parameter values (REQ-002, -004, -007).
fn map_flags(
    major: &CliMajor,
    table: &FlagTable,
    rest: &[String],
    args: &mut dyn ArgParser,
    command_path: &str,
) -> Result<(ReservedFlags, BTreeMap<String, CValue>), Box<Envelope>> {
    let id = &major.command_id;
    let expanded = crate::geo_args::expand(id.as_str(), rest)
        .map_err(|why| usage_box(id, format!("{why} for `{command_path}`")))?;
    let rest = expanded.as_deref().unwrap_or(rest);
    let mut reserved = ReservedFlags::default();
    let mut values: BTreeMap<String, CValue> = BTreeMap::new();
    let mut i = 0;
    while i < rest.len() {
        let arg = &rest[i];
        i += 1;
        let positional = crate::scan_args::positional(id.as_str()) && !arg.starts_with('-');
        if (!arg.starts_with('-') || arg == "-") && !positional {
            return Err(usage_box(id, format!("unexpected argument `{arg}` for `{command_path}`")));
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v)),
            None => (arg.as_str(), None),
        };
        let (flag, inline) = if positional {
            ("--element", Some(arg.as_str()))
        } else {
            crate::scan_args::alias(id.as_str(), flag, inline, rest.get(i))
        };
        let take_value = |i: &mut usize| -> Result<String, Box<Envelope>> {
            if let Some(v) = inline {
                return Ok(v.to_string());
            }
            match rest.get(*i) {
                Some(v) => {
                    *i += 1;
                    Ok(v.clone())
                }
                None => Err(usage_box(id, format!("flag `{flag}` requires a value"))),
            }
        };
        if RESERVED_FLAGS.contains(&flag) {
            if VALUE_FLAGS.contains(&flag) {
                let v = take_value(&mut i)?;
                let slot = if flag == "--params" { &mut reserved.params } else { &mut reserved.project };
                if slot.is_some() {
                    return Err(usage_box(id, format!("flag `{flag}` given more than once")));
                }
                *slot = Some(v);
                continue;
            }
            if inline.is_some() {
                return Err(usage_box(id, format!("flag `{flag}` takes no value")));
            }
            match flag {
                "--json" => reserved.json = true,
                "--dry-run" => reserved.dry_run = true,
                "--app" => reserved.app = true,
                "--confirm-human" => reserved.confirm_human = true,
                "--damaged" => reserved.damaged = true,
                "--version" => reserved.version = true,
                "--si" => reserved.si = true,
                "--show-ids" => reserved.ids = true,
                // `--major` and `--help` were consumed by the tree's resolution.
                _ => {}
            }
            continue;
        }
        let Some(spec) = table.flags.get(flag) else {
            let candidates: Vec<&str> = table.flags.keys().map(String::as_str).collect();
            let msg = match nearest_match(flag, &candidates) {
                Some(s) => format!("unknown flag `{flag}` for `{command_path}`; did you mean `{s}`?"),
                None => format!("unknown flag `{flag}` for `{command_path}`"),
            };
            return Err(usage_box(id, msg));
        };
        let array = spec.is_array();
        if !array && values.contains_key(&spec.property) {
            return Err(usage_box(id, format!("flag `{flag}` given more than once")));
        }
        // A boolean parameter alone means `true`. A word after it that is no flag is its value, so a mistyped
        // one is refused and never taken for something else.
        let alone = inline.is_none() && rest.get(i).is_none_or(|next| next.starts_with('-'));
        let raw = if alone && spec.accepts.without_null().names() == ["boolean"] {
            "true".to_string()
        } else {
            take_value(&mut i)?
        };
        let Some(param) = major.params.iter().find(|p| p.name == spec.property) else {
            return Err(Box::new(Envelope::failed(
                id.as_str(),
                ErrorCode::InternalError,
                "flag table and parameters disagree",
                None,
            )));
        };
        if array && crate::geo_args::from_file(id.as_str(), flag) && !raw.trim_start().starts_with('[') {
            let document = args.read_file(&raw).map_err(|e| answering(id, e))?;
            crate::geo_args::points(document, &mut values).map_err(|why| usage_box(id, format!("`{flag}`: {why}")))?;
            reserved.read.insert(spec.property.clone());
        } else if array {
            let slot = values.entry(spec.property.clone()).or_insert_with(|| CValue::Arr(Vec::new()));
            let CValue::Arr(items) = slot else { return Err(usage_box(id, "expected array value".into())) };
            let parse = |token: &str| args.parse_value(param, token).map_err(|e| answering(id, e));
            match (id.as_str(), flag) {
                ("compare.surface_bin@1", "--bands") | ("cloud.orient_normals@1", "--origin") => {
                    for token in raw.split(',') {
                        items.push(parse(token.trim())?);
                    }
                }
                ("cloud.register_global@1", "--scans") => {
                    items.push(parse(&raw)?);
                    while let Some(token) = rest.get(i).filter(|v| !v.starts_with('-')) {
                        items.push(parse(token)?);
                        i += 1;
                    }
                }
                _ => items.extend(args.array_items(param, &raw).map_err(|e| answering(id, e))?),
            }
        } else {
            let value = if spec.is_object() {
                if id.as_str() == "view.set_colormap@1" && flag == "--spec" && !raw.trim_start().starts_with('{') {
                    // The named example is the distributed preset. Other files
                    // use exactly the approved handle/standard input reader.
                    let source = if raw == "cmap-5bin.json" { "root:builtins/cmap-5bin.json" } else { &raw };
                    reserved.read.insert(spec.property.clone());
                    CValue::Obj(args.read_params(source).map_err(|e| answering(id, e))?)
                } else if crate::geo_args::from_file(id.as_str(), flag) && !raw.trim_start().starts_with('{') {
                    match args.read_file(&raw).map_err(|e| answering(id, e))? {
                        document @ CValue::Obj(_) => {
                            reserved.read.insert(spec.property.clone());
                            document
                        }
                        _ => return Err(usage_box(id, format!("the file for `{flag}` does not hold a JSON object"))),
                    }
                } else {
                    read_object(id, flag, &raw)?
                }
            } else {
                if let Some(why) = crate::scan_args::refusal(id.as_str(), param, &raw) {
                    return Err(usage_box(id, why));
                }
                args.parse_value(param, &raw).map_err(|e| answering(id, e))?
            };
            values.insert(spec.property.clone(), value);
        }
    }
    Ok((reserved, values))
}

/// The pre-send steps in the order of REQ-013, for a session whose principal kind is `kind`.
/// Pure: reads nothing but the tree, the argv, the principal kind and the seams.
pub fn prepare(
    tree: &CliTree,
    kind: PrincipalKind,
    args: &[String],
    parser: &mut dyn ArgParser,
    gate: &dyn Gate,
) -> Prepared {
    // 1. Visibility, and the tree's own resolution over the filtered view.
    let (outcome, view) = resolve_visible(tree, kind, args);
    let ResolveOutcome::Invoke { command_id, json, rest, .. } = outcome else {
        return Prepared::Render { outcome, tree: view };
    };
    let found = view.domains.values().flatten().find_map(|c| {
        c.majors
            .iter()
            .find(|m| m.command_id == command_id)
            .map(|m| (c.path.iter().skip(1).cloned().collect::<Vec<_>>().join(" "), m.clone()))
    });
    let Some((path, major)) = found else {
        let msg = "resolved command major is not in the tree";
        return Prepared::Refused {
            envelope: Envelope::failed(command_id.as_str(), ErrorCode::InternalError, msg, None),
            json,
        };
    };
    let refused = |envelope: Envelope| Prepared::Refused { envelope, json };
    // 2. Class and dry-run checks; `--dry-run` is the exact token, like `--json`.
    let dry_run = rest.iter().any(|a| a == "--dry-run");
    if let Err(e) = gate.class_and_dry_run(&major, dry_run) {
        return refused(*e);
    }
    // 3. Flag mapping with ARGS parsing, then the `--params` document under the flags.
    let help = format!("; `fid {path} --help` shows what it takes");
    let table = match FlagTable::build(&major) {
        Ok(t) => t,
        Err(c) => {
            let details = CValue::Obj(BTreeMap::from([
                ("cli_error".to_string(), CValue::Str(c.code().to_string())),
                ("flag".to_string(), CValue::Str(c.flag.clone())),
                ("property".to_string(), CValue::Str(c.property.clone())),
            ]));
            let msg = c.to_string();
            return refused(Envelope::failed(command_id.as_str(), ErrorCode::InternalError, &msg, Some(details)));
        }
    };
    let (mut reserved, mut values) = match map_flags(&major, &table, &rest, parser, &path) {
        Ok(x) => x,
        Err(e) => return refused(hinted(*e, &format!("{}{help}", params_only_hint(&major, args, &CValue::Null)))),
    };
    // This command runs on the user settings journal. Its project argument
    // names a read-only source, never a project to open for writing.
    if command_id.as_str() == "stats.register_catalog@1" {
        if let Some(handle) = reserved.project.take() {
            values.insert("project".to_string(), CValue::Str(handle));
        }
    }
    let typed: BTreeSet<String> = values.keys().cloned().collect();
    reserved.typed.clone_from(&typed);
    if let Some(source) = &reserved.params {
        let doc = match parser.read_params(source) {
            Ok(d) => d,
            Err(e) => return refused(*answering(&command_id, e)),
        };
        for (k, v) in doc {
            if IDENTITY_FIELDS.contains(&k.as_str()) && !major.params.iter().any(|p| p.name == k) {
                let msg = format!("`--params` may not set `{k}`: the principal comes only from the session");
                return refused(usage(&command_id, msg));
            }
            values.entry(k).or_insert(v);
        }
    }
    // Only what was typed: a number in the document is in the units of the schema.
    let said: BTreeSet<String> = typed.difference(&reserved.read).cloned().collect();
    let checked = crate::written::check(command_id.as_str(), &said, &mut values)
        .and_then(|()| crate::written::typed(command_id.as_str(), &said, &view.params, &mut values));
    if let Err(why) = checked {
        return refused(usage(&command_id, why));
    }
    let params = CValue::Obj(values);
    // 4. Raw-path check, then the required check.
    if let Err(e) = gate.raw_paths(kind, &major, &params) {
        return refused(*e);
    }
    if let CValue::Obj(given) = &params {
        let missing = table.flags.iter().filter(|(_, s)| s.required && !given.contains_key(&s.property));
        let missing: Vec<String> = missing.map(|(flag, _)| format!("`{flag}`")).collect();
        if !missing.is_empty() {
            let s = if missing.len() > 1 { "s" } else { "" };
            let msg = format!("missing required flag{s} {} for `{path}`{help}", missing.join(", "));
            return refused(usage(&command_id, msg));
        }
        if let Some(name) = table.required_params_only.iter().find(|name| !given.contains_key(*name)) {
            let msg = format!("missing required parameter `{name}` for `{path}`; it is given through `--params`{help}");
            return refused(usage(&command_id, msg));
        }
        // REQ-017. Taken for the parameter, `--major` would pick another version of this command and
        // `--version` would do nothing; both would look like an answer to the question asked.
        for name in ["major", "version"] {
            let flag = flag_of(name);
            let used = args.iter().any(|a| a.split_once('=').map_or(a.as_str(), |(f, _)| f) == flag);
            if used && !given.contains_key(name) && major.params.iter().any(|p| p.name == name) {
                let msg = format!("`{flag}` does not set the parameter `{name}` of `{path}`{}", params_only(name));
                return refused(usage(&command_id, msg));
            }
        }
    }
    Prepared::Send { invocation: Invocation { command_id, params, dry_run }, reserved, json, view }
}

// ------------------------------------------------------------------ send and finish

/// The `bus_origin` value a transport sets when the bus pipeline (resolution and VALID) raised
/// the error, as opposed to a command handler.
pub const PIPELINE_ORIGIN: &str = "pipeline";

/// Whether `env` is a failure the bus pipeline raised as a hidden or unknown command
/// (REQ-012). Keys on `bus_code`, `bus_reason` and `bus_origin` in the error details, as the
/// transport carries them. Only `bus_origin: "pipeline"` counts: a handler that answers
/// `not_found/unknown_command` about some other command passes through unchanged.
pub fn is_absent_answer(env: &Envelope) -> bool {
    let Some(CValue::Obj(d)) = env.error.as_ref().and_then(|e| e.details.as_ref()) else {
        return false;
    };
    let text = |k: &str| match d.get(k) {
        Some(CValue::Str(s)) => Some(s.as_str()),
        _ => None,
    };
    let (Some(code), reason) = (text("bus_code"), text("bus_reason")) else {
        return false;
    };
    if text("bus_origin") != Some(PIPELINE_ORIGIN) {
        return false;
    }
    ABSENT_BUS_ERRORS.iter().any(|(c, r)| {
        *c == code
            && match r {
                None => true,
                Some(r) => reason == Some(*r),
            }
    })
}

/// Everything DISPATCH needs besides the argv and the target.
pub struct Dispatch<'a> {
    pub tree: &'a CliTree,
    pub version: &'a str,
    pub args: &'a mut dyn ArgParser,
    pub gate: &'a dyn Gate,
    /// The tracker deadline of the invocation.
    pub timeout: Duration,
}

/// Runs one `fid` argv: the pre-send steps, one invocation through the tracker over `target`,
/// and the final envelope through `AUTO.CLI.OUT`. Returns the exit code (REQ-014).
#[allow(clippy::too_many_arguments)]
pub fn run<C: MonotonicClock, K: KeySource>(
    d: Dispatch<'_>,
    argv: &[String],
    target: &mut dyn TargetTransport,
    clock: C,
    keys: K,
    progress: &mut dyn ProgressSubscriber,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> ExitCode {
    let kind = target.principal_kind();
    let (invocation, form, view) = match prepare(d.tree, kind, argv, d.args, d.gate) {
        Prepared::Render { outcome, tree } => return crate::render_outcome(&tree, d.version, outcome, stdout, stderr),
        Prepared::Refused { envelope, json } => return Output::new(json, stdout, stderr).finish(&envelope),
        Prepared::Send { invocation, json, view, reserved } => (invocation, (json, reserved), view),
    };
    let form = (form.0, &form.1);
    deliver(target, invocation, &view, form, (d.version, d.timeout), argv, clock, keys, progress, stdout, stderr)
}

/// The send and the answer of a prepared invocation over `target`, which is open. The answer is JSON,
/// or readable text, in SI and with IDs if the flags say so. `of` is the
/// version of the program and the deadline.
#[allow(clippy::too_many_arguments)]
pub(crate) fn deliver<C: MonotonicClock, K: KeySource>(
    target: &mut dyn TargetTransport,
    mut invocation: Invocation,
    view: &CliTree,
    (json, flags): (bool, &ReservedFlags),
    of: (&str, Duration),
    argv: &[String],
    clock: C,
    mut keys: K,
    progress: &mut dyn ProgressSubscriber,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> ExitCode {
    let (version, timeout) = of;
    let id = invocation.command_id.clone();
    // REQ-008: headless and target-free invocations go on the process's `cli` channel.
    if matches!(target.kind(), TargetKind::Headless | TargetKind::None) {
        let ch = target.channel();
        if ch.kind != ChannelKind::Cli || ch.identity.is_empty() || ch.session.is_empty() {
            let msg = "the target's channel is not an authenticated `cli` channel; nothing was sent";
            return Output::new(json, stdout, stderr).finish(&Envelope::failed(
                id.as_str(),
                ErrorCode::InternalError,
                msg,
                None,
            ));
        }
    }
    let refs = view.refs.get(id.as_str());
    if crate::names::asks(refs, &flags.typed, &invocation.params) {
        let all = match all_elements(target, &clock, &mut keys, timeout) {
            Ok(all) => all,
            // For example that no project is open: the answer is that of the lookup, to this command.
            Err(mut refused) => {
                refused.command_id = id.as_str().to_string();
                return Output::new(json, stdout, stderr).finish(&target.advice().on(*refused));
            }
        };
        match crate::names::resolve(refs, &flags.typed, &mut invocation.params, &all) {
            Ok(said) => {
                let mut out = Output::new(json, stdout, stderr);
                said.iter().for_each(|line| out.log(line));
            }
            Err(why) => {
                return Output::new(json, stdout, stderr).finish(&usage(&id, format!("{why}; nothing was run")))
            }
        }
    }
    if id.as_str().starts_with("program.") {
        let checked = by_program(target, &mut invocation, &flags.typed, &view.params, &clock, &mut keys, timeout);
        if let Err(mut refused) = checked {
            refused.command_id = id.as_str().to_string();
            return Output::new(json, stdout, stderr).finish(&target.advice().on(*refused));
        }
    }
    let units = (!flags.si).then_some(view.units);
    for (name, metres) in crate::written::understood(id.as_str(), &flags.typed, &invocation.params) {
        if let Some(said) = crate::units::lengths(&metres, units) {
            Output::new(json, stdout, stderr).log(&format!("{name}: {said}"));
        }
    }
    let (given, tried) = (given(&invocation.params), is_trial(&invocation.params));
    // What came in a document has its units in the schema; a reader is told where nobody said one.
    let plain = match (&invocation.params, view.params.get(id.as_str())) {
        (CValue::Obj(all), Some(schema)) => {
            let from_a_document = |name: &str| !flags.typed.contains(name) || flags.read.contains(name);
            fid_surface::plain::plain_numbers(id.as_str(), schema, all, &from_a_document)
        }
        _ => Vec::new(),
    };
    let envelope = send(target, clock, keys, progress, invocation, timeout);
    let envelope = target.advice().on(envelope);
    if is_absent_answer(&envelope) {
        let (outcome, tree) = absent_refusal(view, &id, argv);
        return crate::render_outcome(&tree, version, outcome, stdout, stderr);
    }
    if envelope.error.is_none() {
        let mut out = Output::new(json, stdout, stderr);
        for one in plain.iter().take(MOST_NOTES) {
            out.log(&format!("note: {}", one.note(&|kind, x| crate::units::shown(kind, x, units))));
        }
        if plain.len() > MOST_NOTES {
            out.log(&format!("note: and {} more parameters with such numbers", plain.len() - MOST_NOTES));
        }
    }
    let people = view.terminal.map(|width| People {
        width,
        ids: flags.ids,
        next: next_step(view, &envelope, &given, flags.project.as_deref()),
        takes: takes(view, id.as_str()),
        tried,
    });
    let out = Output::new(json, stdout, stderr).for_people(people);
    // The result of a dry run is not that of the command, but its events.
    let events = (envelope.outcome == fid_surface::Outcome::DryRun)
        .then(|| crate::units::of_events(view.results.get(crate::units::SHOWS)))
        .flatten();
    let schema = events.as_ref().or_else(|| view.results.get(id.as_str()));
    if flags.si { out.in_si(schema) } else { out.in_units(view.units, schema) }.finish(&envelope)
}

/// Lends the clock and the keys to a question before the call, which needs them too.
struct Lent<T>(T);

impl<C: MonotonicClock> MonotonicClock for Lent<&C> {
    fn now(&self) -> Duration {
        self.0.now()
    }
}

impl<K: KeySource> KeySource for Lent<&mut K> {
    fn next_key(&mut self) -> Uuid {
        self.0.next_key()
    }
}

/// Most notes about numbers without a unit.
const MOST_NOTES: usize = 10;

/// A version of a program as `program.show` has it: the open draft, else the newest one.
struct Shown {
    steps: Vec<CValue>,
    state: String,
    digest: String,
}

/// The steps of `program` as `program.show` has them.
fn steps_of<C: MonotonicClock, K: KeySource>(
    target: &mut dyn TargetTransport,
    program: &str,
    clock: &C,
    keys: &mut K,
    timeout: Duration,
) -> Result<Shown, Box<Envelope>> {
    use crate::patches::{member, next, rows, text, SHOW};
    let broken = |why: &str| Box::new(Envelope::failed(SHOW, ErrorCode::InternalError, why, None));
    let Ok(command_id) = CommandId::parse(SHOW) else { return Err(broken("no such command")) };
    let mut params = BTreeMap::from([("program".to_string(), CValue::Str(program.to_string()))]);
    let mut all = Vec::new();
    loop {
        let show = Invocation { command_id: command_id.clone(), params: CValue::Obj(params.clone()), dry_run: false };
        let answer = send(target, Lent(clock), Lent(&mut *keys), &mut (), show, timeout);
        if answer.error.is_some() {
            return Err(Box::new(answer));
        }
        let page = answer.result.as_ref().and_then(|page| Some((page, rows(page)?)));
        let Some((page, rows)) = page else { return Err(broken("the steps of the program could not be read")) };
        all.extend_from_slice(rows);
        match next(page) {
            // One that does not go on would never end.
            Some(next) if params.get("cursor") != Some(next) => {
                params.insert("cursor".to_string(), next.clone());
            }
            _ => {
                let of = |key: &str| text(member(page, key)).unwrap_or_default().to_string();
                return Ok(Shown { steps: all, state: of("state"), digest: of("program_digest") });
            }
        }
    }
}

/// Checks what was typed for the steps or the parameters of a program, which only the program can explain.
fn by_program<C: MonotonicClock, K: KeySource>(
    target: &mut dyn TargetTransport,
    call: &mut Invocation,
    typed: &BTreeSet<String>,
    schemas: &BTreeMap<String, CValue>,
    clock: &C,
    keys: &mut K,
    timeout: Duration,
) -> Result<(), Box<Envelope>> {
    let id = call.command_id.clone();
    let refused = |why: String| usage(&id, format!("{why}; nothing was run"));
    if let Some(program) = crate::bindings::asks(id.as_str(), typed, &call.params) {
        let shown = steps_of(target, &program, clock, keys, timeout)?;
        // Without a digest a trial runs the draft, or the newest released version if there is no draft; anything
        // else runs the latter. The steps are those of the draft if there is one.
        let member = |key: &str| crate::patches::member(&call.params, key);
        let trial = member("trial") == Some(&CValue::Bool(true));
        let seen = match crate::patches::text(member("program_digest")) {
            Some(digest) => digest == shown.digest,
            None if trial => ["draft", "released"].contains(&shown.state.as_str()),
            None => shown.state == "released",
        };
        return crate::bindings::check(id.as_str(), typed, &shown.steps, !seen, schemas, &mut call.params)
            .map_err(|why| Box::new(refused(why)));
    }
    let command = match crate::patches::asks(id.as_str(), typed, &call.params) {
        None => None,
        Some((program, step)) => {
            let (program, step) = (program.to_string(), step.to_string());
            let rows = steps_of(target, &program, clock, keys, timeout)?.steps;
            // What a number in the change means is not known without the step, so it is not sent.
            crate::patches::command_of(&rows, &step).ok_or_else(|| {
                let why = format!("the program has no step {}; nothing was run", crate::args::escaped(&step, 60));
                Box::new(Envelope::failed(id.as_str(), ErrorCode::NotFound, &why, None))
            })?
        }
    };
    crate::patches::check(id.as_str(), typed, command.as_deref(), schemas, &mut call.params)
        .map_err(|why| Box::new(refused(why)))
}

/// The elements of the open project, for the names that were typed.
fn all_elements<C: MonotonicClock, K: KeySource>(
    target: &mut dyn TargetTransport,
    clock: &C,
    keys: &mut K,
    timeout: Duration,
) -> Result<Vec<crate::names::Element>, Box<Envelope>> {
    let broken = |why: &str| Box::new(Envelope::failed(crate::names::LIST, ErrorCode::InternalError, why, None));
    let Ok(command_id) = CommandId::parse(crate::names::LIST) else { return Err(broken("no such command")) };
    let mut all = Vec::new();
    let mut params = BTreeMap::new();
    let mut again = 0;
    loop {
        let list = Invocation { command_id: command_id.clone(), params: CValue::Obj(params.clone()), dry_run: false };
        let answer = send(target, Lent(clock), Lent(&mut *keys), &mut (), list, timeout);
        if answer.error.is_some() {
            // Somebody else changed the project between two pages, so the first one is no longer right either.
            if !params.is_empty() && again < 3 {
                again += 1;
                all.clear();
                params.clear();
                continue;
            }
            return Err(Box::new(answer));
        }
        let page = answer.result.as_ref().and_then(crate::names::elements);
        let Some((page, next)) = page else { return Err(broken("the elements could not be listed")) };
        all.extend(page);
        // A token that does not go on would never end.
        match next.map(CValue::Str) {
            Some(next) if params.get("page_token") != Some(&next) => {
                params.insert("page_token".to_string(), next);
            }
            _ => return Ok(all),
        }
    }
}

/// REQ-001: exactly one invocation through the tracker; waits for its final envelope.
fn send<C: MonotonicClock, K: KeySource>(
    target: &mut dyn TargetTransport,
    clock: C,
    keys: K,
    progress: &mut dyn ProgressSubscriber,
    inv: Invocation,
    timeout: Duration,
) -> Envelope {
    let id = inv.command_id.clone();
    let internal = |msg: &str| Envelope::failed(id.as_str(), ErrorCode::InternalError, msg, None);
    let mut tracker = Tracker::new(Lend(target), clock, keys);
    let submitted = if inv.dry_run {
        tracker.submit_dry_run(inv.command_id, inv.params, timeout)
    } else {
        tracker.submit(inv.command_id, inv.params, timeout)
    };
    let handle = match submitted {
        Ok(h) => h,
        Err(e) => return internal(&format!("the invocation could not be tracked: {e}")),
    };
    loop {
        if matches!(tracker.state(handle), Some(State::Finished(_)) | None) {
            break;
        }
        if tracker.pump(progress) == 0 && !matches!(tracker.state(handle), Some(State::Finished(_))) {
            tracker.transport_mut().0.idle();
        }
    }
    match tracker.take(handle) {
        Some(report) => report.envelope,
        None => internal("the tracker lost the invocation"),
    }
}
