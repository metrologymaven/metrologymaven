//! Where a command runs (spec nodes `AUTO.CLI.TARGET.SELECT` and `AUTO.CLI.TARGET.HEADLESS`).
//!
//! [`run`] is the whole way of one `fid` command: the checks of [`crate::dispatch::prepare`], the
//! choice of the target ([`resolve_target`]), the confirmation by a person if `--confirm-human`
//! asks for it, the opening of the project, and one invocation. Whatever is refused before the
//! project is opened leaves the project untouched, and nobody is asked to confirm a command that
//! would be refused anyway.
//!
//! This crate may link neither the bus nor the store (REQ-CORE.BUS.LINT-004), so it opens, locks
//! and confirms nothing itself: the program's entry point does, as the [`Connector`].

use std::collections::BTreeMap;
use std::fmt;
use std::io::Write;

use fid_bus_api::{ApiError, ApiReply};
use fid_canon::CValue;
use fid_surface::inproc::envelope_for;
use fid_surface::jobs::{KeySource, MonotonicClock, ProgressSubscriber};
use fid_surface::roots::{is_handle, may_pass_raw_path, PrincipalKind, RootError};
use fid_surface::{Envelope, ErrorCode};
use fid_types::{CommandId, Digest, SideEffect};

use crate::args::escaped;
use crate::dispatch::{
    deliver, hinted, params_only_hint, prepare, resolve_visible, usage_detail, visible_view, Advice, Dispatch,
    Prepared, ReservedFlags, TargetTransport,
};
use crate::tree::ResolveOutcome;
use crate::{ExitCode, Output};

/// Names the project when neither `--project` nor `--app` is given.
pub const PROJECT_VARIABLE: &str = "FID_PROJECT";

/// The flag that names the running app.
const APP: &str = "--app";
/// Goes on with a project whose last entries are lost (D-134).
const ACCEPT_LOSS: &str = "journal.accept_loss@1";
/// The flag that asks for the confirmation by a person.
const CONFIRM: &str = "--confirm-human";
/// The read that writes a checkpoint (`CORE.PRJ.CONT.LIFE` REQ-003).
const CLOSE_PROJECT: &str = "project.close_project@1";
/// Longest text of the system or of a lock record that a message repeats, in characters.
const DETAIL_CHARS: usize = 300;
/// Longest text of the storage layer that a message repeats: at its end it says what to do. A name of the
/// computer that has a lock can be in it.
const ADVICE_CHARS: usize = 1200;

/// Where a command runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// In this process, over the project with this value: a root handle or a path.
    Headless { project: String },
    /// In the running app.
    App,
    /// In this process, without a project.
    None,
}

/// Why no target was selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetError {
    /// `--project` and `--app`.
    Conflict,
    /// The command needs a project and none is named.
    NoProject,
    /// `--confirm-human` without a project, whose journal is where a confirmation is recorded.
    ConfirmNeedsProject,
}

impl TargetError {
    /// The stable name, in the error details as `cli_error`.
    pub const fn code(self) -> &'static str {
        match self {
            TargetError::Conflict => "target_conflict",
            TargetError::NoProject => "no_project_selected",
            TargetError::ConfirmNeedsProject => "confirmation_needs_project",
        }
    }
}

impl fmt::Display for TargetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TargetError::Conflict => f.write_str("`--project` and `--app` name two places to run; give one of them"),
            TargetError::NoProject => {
                write!(f, "this command needs a project; name it with `--project` or in {PROJECT_VARIABLE}")
            }
            TargetError::ConfirmNeedsProject => {
                write!(
                    f,
                    "a confirmation is recorded in the project; name one with `--project` or leave out `{CONFIRM}`"
                )
            }
        }
    }
}

/// Selects the target. A flag wins over `variable`, the value of [`PROJECT_VARIABLE`], which is for
/// commands that need a project; an empty variable counts as none.
pub fn resolve_target(
    flags: &ReservedFlags,
    variable: Option<&str>,
    needs_project: bool,
) -> Result<Target, TargetError> {
    match (&flags.project, flags.app) {
        (Some(_), true) => Err(TargetError::Conflict),
        (Some(project), false) => Ok(Target::Headless { project: project.clone() }),
        (None, true) => Ok(Target::App),
        (None, false) => match variable {
            _ if !needs_project => Ok(Target::None),
            Some(project) if !project.is_empty() => Ok(Target::Headless { project: project.to_owned() }),
            _ => Err(TargetError::NoProject),
        },
    }
}

/// How a project is named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectRef {
    /// `root:<root>/<path>`.
    Handle(String),
    /// A path, which only a person may give.
    RawPath(String),
}

/// How a project is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    /// Without the write lock.
    Read,
    /// With the write lock.
    Write,
}

impl OpenMode {
    /// A read or a computation commits nothing; every other class can write to the record, if only
    /// a request. One arm per class and no wildcard.
    pub const fn of(class: SideEffect) -> OpenMode {
        match class {
            SideEffect::R0 | SideEffect::R1 => OpenMode::Read,
            SideEffect::W1
            | SideEffect::W2
            | SideEffect::W3
            | SideEffect::X1
            | SideEffect::I1
            | SideEffect::D1
            | SideEffect::M1
            | SideEffect::S1
            | SideEffect::A0 => OpenMode::Write,
        }
    }
}

/// The process that holds a project's write lock, as its lock record names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    pub host: String,
    /// When it took the lock, in UTC.
    pub since: String,
}

/// Why a project was not opened.
#[derive(Debug, Clone, PartialEq)]
pub enum OpenError {
    /// The bus's refusal, for example `policy/raw_path_refused` or `policy/outside_root`.
    Bus(ApiError),
    /// Another process holds the write lock; who, if its lock record could be read. `advice` is what a
    /// person can do if it cannot be seen from here whether that process still has the project open.
    Locked { holder: Option<Holder>, advice: Option<String> },
    /// Any other answer of the storage layer: its code and detail.
    Store { code: String, detail: String },
}

/// What the program's entry point offers: the session of this process, and the places a command
/// can run in.
pub trait Connector {
    /// The principal kind of the session now, as the bus derives it.
    fn principal_kind(&self) -> PrincipalKind;
    /// Asks the system to confirm that a person is present. Who is asked is the bus's choice.
    fn confirm_human(&mut self) -> Result<(), ApiError>;
    /// The next project may be read although it is damaged, without what is lost (D-134). What is missing is
    /// told as a warning.
    fn read_damaged(&mut self) {}
    /// The next project may be opened for writing although its last entries are lost, for the one command that
    /// records that ([`ACCEPT_LOSS`]).
    fn accept_loss(&mut self) {}
    /// Whether the command can run without a project.
    fn runs_without_project(&self, command: &CommandId) -> bool;
    /// Opens the project and moves the session to it. Dropping the transport closes the session and
    /// then releases the project with its lock.
    fn open(self: Box<Self>, project: ProjectRef, mode: OpenMode) -> Result<Box<dyn TargetTransport>, OpenError>;
    /// Commit a pending presence confirmation to the user's separate
    /// settings journal before checking the principal and dispatching.
    fn open_settings(self: Box<Self>) -> Result<Box<dyn TargetTransport>, OpenError> {
        Err(OpenError::Store { code: "no_user_settings".into(), detail: "user settings are unavailable".into() })
    }
    /// What to add to a refusal that is made before there is a target.
    fn advice(&self) -> Advice {
        Advice::default()
    }
    /// Where the running app announces itself; `None` if this computer does not say.
    fn app(&self) -> Option<fid_ctrl::client::Target> {
        None
    }
    /// The session without a project.
    fn without_project(self: Box<Self>) -> Box<dyn TargetTransport>;
}

fn details<const N: usize>(pairs: [(&str, CValue); N]) -> Option<CValue> {
    Some(CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect::<BTreeMap<_, _>>()))
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

impl OpenError {
    /// The answer to `command`, which was not run.
    fn envelope(self, command: &CommandId) -> Envelope {
        let id = command.as_str();
        match self {
            OpenError::Bus(e) => envelope_for(command, &ApiReply::Failed(e)),
            OpenError::Locked { holder, advice } => {
                let (who, named) = match holder {
                    Some(Holder { pid, host, since }) => {
                        let host = escaped(&host, DETAIL_CHARS);
                        let since = escaped(&since, DETAIL_CHARS);
                        let named =
                            [("host", text(&host)), ("pid", CValue::Num(f64::from(pid))), ("since", text(&since))];
                        (format!("process {pid} on {host} since {since}"), details(named).unwrap_or(CValue::Null))
                    }
                    None => ("another process".to_owned(), CValue::Null),
                };
                let m = match advice {
                    Some(advice) => {
                        format!("the project is locked; nothing was run. {}", escaped(&advice, ADVICE_CHARS))
                    }
                    None => format!(
                        "the project is open for writing in {who}; nothing was run. An AI client that is connected to \
                         the project holds it until that client is closed"
                    ),
                };
                // The reason of the bus for the same refusal by `project.open_project@1`, so that a script
                // has one name to look for.
                let reason = ("bus_reason", text("project_locked"));
                let d = details([reason, ("cli_error", text("locked")), ("holder", named)]);
                Envelope::failed(id, ErrorCode::Conflict, &m, d)
            }
            OpenError::Store { code, detail } => {
                let m = format!("the project could not be opened: {}", escaped(&detail, ADVICE_CHARS));
                let d = details([("cli_error", text("project_not_opened")), ("store_error", text(&code))]);
                Envelope::failed(id, ErrorCode::PreconditionFailed, &m, d)
            }
        }
    }
}

/// The refusal of a command whose confirmation by a person failed.
fn not_confirmed(id: &CommandId, why: &str) -> Envelope {
    let m = format!("human_confirmation_failed: {}; nothing was run", escaped(why, DETAIL_CHARS));
    let d = details([("cli_error", text("human_confirmation_failed"))]);
    Envelope::failed(id.as_str(), ErrorCode::PolicyRefused, &m, d)
}

/// The commands a person confirms on their own journal, not on that of a project.
const CONFIRMED_BY_THE_USER: [&str; 3] =
    ["settings.set_admin_value@1", "settings.set_telemetry_consent@1", "stats.register_catalog@1"];

/// Whether a command that can run without a project is about the one that is named: the values in
/// force depend on it, and a change of scope `project` is one of it.
fn about_the_project(id: &str, params: &CValue) -> bool {
    let scope = match params {
        CValue::Obj(o) => o.get("scope"),
        _ => None,
    };
    match id {
        "settings.list_values@1" => true,
        "settings.set_value@1" | "settings.reset_value@1" => scope == Some(&text("project")),
        _ => false,
    }
}

/// Opens the target of `command` (REQ-AUTO.CLI.TARGET.HEADLESS-003 .. -006). `kind` is the
/// principal kind the command was checked for; the session that comes back has it, or is dropped.
#[allow(clippy::too_many_arguments)]
fn connect(
    mut connector: Box<dyn Connector + '_>,
    flags: &ReservedFlags,
    variable: Option<&str>,
    kind: PrincipalKind,
    command: &CommandId,
    class: SideEffect,
    params: &CValue,
    manifest: &Digest,
) -> Result<Box<dyn TargetTransport>, Box<Envelope>> {
    let id = command.as_str();
    let needs_project = !connector.runs_without_project(command);
    // These work without a project, and on the one that is named where they are about one.
    let named = variable.is_some_and(|project| !project.is_empty());
    let needs_project = needs_project || (named && about_the_project(id, params));
    let usage = |e: TargetError| usage_detail(id, e.code(), format!("{e}; nothing was run"));
    let target = resolve_target(flags, variable, needs_project).map_err(usage)?;
    let project = match target {
        Target::App => {
            if flags.confirm_human {
                return Err(Box::new(not_confirmed(command, "the running app cannot be asked for a confirmation")));
            }
            return Ok(Box::new(crate::app::connect(connector.app(), manifest, command)?));
        }
        Target::None if flags.confirm_human && !CONFIRMED_BY_THE_USER.contains(&id) => {
            return Err(usage(TargetError::ConfirmNeedsProject));
        }
        Target::None => None,
        Target::Headless { project } if is_handle(&project) => Some(ProjectRef::Handle(project)),
        Target::Headless { project } if may_pass_raw_path(kind) => Some(ProjectRef::RawPath(project)),
        Target::Headless { .. } => {
            let param = "--project".to_owned();
            return Err(Box::new(RootError::RawPathRefused { kind, param }.to_envelope(id)));
        }
    };
    if id == ACCEPT_LOSS {
        connector.accept_loss();
    }
    if flags.damaged {
        connector.read_damaged();
    }
    if flags.confirm_human {
        connector
            .confirm_human()
            .map_err(|e| Box::new(not_confirmed(command, &format!("{}/{}: {}", e.code(), e.reason(), e.detail()))))?;
    }
    // The journal takes the confirmation, so also a read opens the project for writing then. Closing
    // is a read by class and writes the last checkpoint, which needs the lock (D-083).
    let writes = flags.confirm_human || id == CLOSE_PROJECT;
    let mode = if writes { OpenMode::Write } else { OpenMode::of(class) };
    let transport = match project {
        Some(project) => connector.open(project, mode).map_err(|e| Box::new(e.envelope(command)))?,
        None if flags.confirm_human => connector.open_settings().map_err(|e| Box::new(e.envelope(command)))?,
        None => connector.without_project(),
    };
    if transport.principal_kind() == kind {
        Ok(transport)
    } else {
        let is = transport.principal_kind();
        Err(Box::new(not_confirmed(command, &format!("the session is that of a {is} principal, not of a {kind} one"))))
    }
}

/// [`prepare`] for the session that `connector` offers, and the principal kind it was done for.
/// With `--confirm-human` the command is checked as that of a person before one is asked, but over
/// the tree of `base`: what only a person may see stays absent, also if it is a newer major of the
/// same command (REQ-AUTO.CLI.DISPATCH-010).
fn prepare_for(d: &mut Dispatch<'_>, argv: &[String], base: PrincipalKind) -> (Prepared, PrincipalKind) {
    let visible = || matches!(resolve_visible(d.tree, base, argv).0, ResolveOutcome::Invoke { .. });
    let asks = argv.iter().any(|a| a == CONFIRM);
    if asks && visible() {
        let tree = visible_view(d.tree, base);
        return (prepare(&tree, PrincipalKind::Human, argv, d.args, d.gate), PrincipalKind::Human);
    }
    (prepare(d.tree, base, argv, d.args, d.gate), base)
}

/// Runs one `fid` argv in the target it names, and releases the target before it returns.
/// `variable` is the value of [`PROJECT_VARIABLE`], read once by the caller.
#[allow(clippy::too_many_arguments)]
pub fn run<C: MonotonicClock, K: KeySource>(
    mut d: Dispatch<'_>,
    argv: &[String],
    variable: Option<&str>,
    connector: Box<dyn Connector + '_>,
    clock: C,
    keys: K,
    progress: &mut dyn ProgressSubscriber,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> ExitCode {
    let advice = connector.advice();
    // In the app the session is that of an agent, whoever starts this program.
    let app = argv.iter().any(|a| a == APP);
    let base = if app { PrincipalKind::Agent } else { connector.principal_kind() };
    let (prepared, kind) = prepare_for(&mut d, argv, base);
    let (invocation, reserved, json, view) = match prepared {
        Prepared::Render { outcome, tree } => return crate::render_outcome(&tree, d.version, outcome, stdout, stderr),
        Prepared::Refused { envelope, json } => return Output::new(json, stdout, stderr).finish(&advice.on(envelope)),
        Prepared::Send { invocation, reserved, json, view } => (invocation, reserved, json, view),
    };
    let asks = argv.iter().any(|a| a == CONFIRM);
    if let Some(flag) = [(APP, app && !reserved.app), (CONFIRM, asks && !reserved.confirm_human)]
        .into_iter()
        .find_map(|(flag, stray)| stray.then_some(flag))
    {
        let m = format!("`{flag}` stands where a value belongs; a value of that text is written `--flag={flag}`");
        let envelope = usage_detail(invocation.command_id.as_str(), "ambiguous_flag", m);
        return Output::new(json, stdout, stderr).finish(&envelope);
    }
    let major = view.domains.values().flatten().flat_map(|c| &c.majors).find(|m| m.command_id == invocation.command_id);
    let opened = match major {
        Some(m) => {
            let id = &invocation.command_id;
            connect(
                connector,
                &reserved,
                variable,
                kind,
                id,
                m.side_effect,
                &invocation.params,
                &d.tree.manifest_digest,
            )
            .map_err(|e| Box::new(hinted(*e, &params_only_hint(m, argv, &invocation.params))))
        }
        None => {
            let (id, m) = (invocation.command_id.as_str(), "the command is not in the tree; nothing was run");
            Err(Box::new(Envelope::failed(id, ErrorCode::InternalError, m, None)))
        }
    };
    let mut transport = match opened {
        Ok(transport) => transport,
        Err(envelope) => return Output::new(json, stdout, stderr).finish(&advice.on(*envelope)),
    };
    show_warnings(transport.as_mut(), json, stdout, stderr);
    let exit = deliver(
        transport.as_mut(),
        invocation,
        &view,
        (json, &reserved),
        (d.version, d.timeout),
        argv,
        clock,
        keys,
        progress,
        stdout,
        stderr,
    );
    // A command can open a project of its own.
    show_warnings(transport.as_mut(), json, stdout, stderr);
    exit
}

/// Shows on `stderr` what the target has to tell the user.
fn show_warnings(target: &mut dyn TargetTransport, json: bool, stdout: &mut dyn Write, stderr: &mut dyn Write) {
    let mut out = Output::new(json, stdout, stderr);
    for warning in target.take_warnings() {
        out.warn(&escaped(&warning, ADVICE_CHARS));
    }
}
