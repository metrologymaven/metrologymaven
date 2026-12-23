//! Acceptance tests of spec nodes `AUTO.CLI.TARGET.SELECT` and `AUTO.CLI.TARGET.HEADLESS`, with a
//! fake connector that writes down what is asked of it, in order. The real one, with a real
//! project, is tested in `fid-compose`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use fid_bus_api::{ApiError, ApiStage};
use fid_canon::{parse, CValue};
use fid_cli::args::{Args, HandleReader};
use fid_cli::dispatch::{Channel, ChannelKind, Dispatch, ReservedFlags, TargetKind, TargetTransport};
use fid_cli::gate::PreSend;
use fid_cli::target::{resolve_target, run, Connector, Holder, OpenError, OpenMode, ProjectRef, Target};
use fid_cli::tree::{emit, parse_tree, CliTree};
use fid_cli::ExitCode;
use fid_surface::jobs::{uuid_v7, BusEvent, BusRequest, BusTransport, CountingKeySource, ManualClock, SendError};
use fid_surface::roots::PrincipalKind;
use fid_surface::{project, Envelope, ErrorCode, Outcome};
use fid_types::{CommandId, SideEffect};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

fn tree(manifest: &str) -> CliTree {
    let bytes = std::fs::read(fixtures().join("manifest").join(manifest)).unwrap();
    parse_tree(&emit(&project(&bytes).unwrap()).unwrap().bytes).unwrap()
}

type Log = Rc<RefCell<Vec<String>>>;

/// What the fake connector does. The default is a session of a script that opens every project.
#[derive(Default)]
struct Fake {
    /// Commands that run without a project.
    free: Vec<&'static str>,
    /// Whether a person confirms, and whether the session is theirs then.
    confirms: bool,
    upgraded: bool,
    /// The refusal of every project.
    refusal: Option<OpenError>,
    /// What the target has to tell the user.
    warnings: Vec<&'static str>,
}

struct FakeConnector {
    fake: Fake,
    asked: bool,
    log: Log,
}

impl FakeConnector {
    fn session(&self, kind: TargetKind) -> Box<dyn TargetTransport> {
        let principal = if self.asked && self.fake.upgraded { PrincipalKind::Human } else { PrincipalKind::Script };
        let warnings = self.fake.warnings.iter().map(|w| w.to_string()).collect();
        Box::new(FakeSession { kind, principal, inbox: VecDeque::new(), log: Rc::clone(&self.log), warnings })
    }
}

impl Connector for FakeConnector {
    fn principal_kind(&self) -> PrincipalKind {
        PrincipalKind::Script
    }

    fn confirm_human(&mut self) -> Result<(), ApiError> {
        self.log.borrow_mut().push("confirm".to_string());
        self.asked = self.fake.confirms;
        if self.fake.confirms {
            Ok(())
        } else {
            Err(ApiError::new("upgrade_refused", "declined", "the person said \u{1b}no", ApiStage::Session).unwrap())
        }
    }

    fn runs_without_project(&self, command: &CommandId) -> bool {
        self.fake.free.contains(&command.as_str())
    }

    fn open(self: Box<Self>, project: ProjectRef, mode: OpenMode) -> Result<Box<dyn TargetTransport>, OpenError> {
        self.log.borrow_mut().push(format!("open {project:?} {mode:?}"));
        match self.fake.refusal.clone() {
            Some(refusal) => Err(refusal),
            None => Ok(self.session(TargetKind::Headless)),
        }
    }

    fn without_project(self: Box<Self>) -> Box<dyn TargetTransport> {
        self.log.borrow_mut().push("no project".to_string());
        self.session(TargetKind::None)
    }
}

struct FakeSession {
    kind: TargetKind,
    principal: PrincipalKind,
    inbox: VecDeque<BusEvent>,
    log: Log,
    warnings: Vec<String>,
}

impl Drop for FakeSession {
    fn drop(&mut self) {
        self.log.borrow_mut().push("close".to_string());
    }
}

impl BusTransport for FakeSession {
    fn send(&mut self, r: &BusRequest) -> Result<(), SendError> {
        self.log.borrow_mut().push(format!("send {}", r.command.as_str()));
        let (key, job) = (r.key, uuid_v7(0x0191_0000_0000, 1));
        let envelope = Box::new(Envelope::computed(r.command.as_str(), CValue::Null));
        self.inbox.push_back(BusEvent::Accepted { key, job });
        self.inbox.push_back(BusEvent::Finished { key, job, envelope });
        Ok(())
    }

    fn recv(&mut self) -> Option<BusEvent> {
        self.inbox.pop_front()
    }
}

impl TargetTransport for FakeSession {
    fn kind(&self) -> TargetKind {
        self.kind
    }

    fn channel(&self) -> Channel {
        Channel { kind: ChannelKind::Cli, identity: "user-a".to_string(), session: "cli#1".to_string() }
    }

    fn principal_kind(&self) -> PrincipalKind {
        self.principal
    }

    fn take_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut self.warnings)
    }
}

struct NoFiles;

impl HandleReader for NoFiles {
    fn open(&mut self, _: &str) -> Result<Box<dyn std::io::Read + '_>, String> {
        Err("no files here".to_string())
    }
}

struct Ran {
    exit: ExitCode,
    out: String,
    err: String,
    log: Vec<String>,
}

impl Ran {
    fn envelope(&self) -> Envelope {
        Envelope::decode(self.out.strip_suffix('\n').unwrap().as_bytes()).unwrap()
    }

    /// The code and the message of the refusal, and its `cli_error`.
    fn refusal(&self) -> (ErrorCode, String, Option<String>) {
        let error = self.envelope().error.unwrap();
        let named = match &error.details {
            Some(CValue::Obj(d)) => match d.get("cli_error") {
                Some(CValue::Str(s)) => Some(s.clone()),
                _ => None,
            },
            _ => None,
        };
        (error.code, error.message, named)
    }
}

/// Runs `fid <argv>` over `cli-gate.json`, which has one command of every class.
fn fid(fake: Fake, variable: Option<&str>, argv: &str) -> Ran {
    fid_over(&tree("cli-gate.json"), fake, variable, argv)
}

fn fid_over(tree: &CliTree, fake: Fake, variable: Option<&str>, argv: &str) -> Ran {
    let argv: Vec<String> = argv.split(' ').map(str::to_string).collect();
    let log = Log::default();
    let connector = Box::new(FakeConnector { fake, asked: false, log: Rc::clone(&log) });
    let mut parser = Args { stdin: &mut std::io::empty(), handles: &mut NoFiles };
    let timeout = Duration::from_secs(5);
    let d = Dispatch { tree, version: "0.0.1", args: &mut parser, gate: &PreSend, timeout };
    let (mut out, mut err) = (vec![], vec![]);
    let keys = CountingKeySource::new(0x0190_0000_0000);
    let exit = run(d, &argv, variable, connector, ManualClock::new(), keys, &mut (), &mut out, &mut err);
    let log = log.borrow().clone();
    Ran { exit, out: String::from_utf8(out).unwrap(), err: String::from_utf8(err).unwrap(), log }
}

/// What the target has to tell the user goes to stderr, once, and leaves the answer and the exit code alone.
#[test]
fn a_warning_of_the_target_is_shown() {
    for argv in ["demo run-w2 --project root:p/a.fid --json", "demo run-w2 --project root:p/a.fid"] {
        let run = |warnings| fid(Fake { warnings, ..Fake::default() }, None, argv);
        let (quiet, warned) = (run(vec![]), run(vec!["the lock was taken over\u{1b}[2J"]));
        assert_eq!((warned.exit, &warned.out), (quiet.exit, &quiet.out));
        assert_eq!(warned.err.lines().filter(|l| l.starts_with("warning: ")).count(), 1, "{}", warned.err);
        assert!(warned.err.contains(r"warning: the lock was taken over\u{1b}[2J"), "{}", warned.err);
        assert!(!quiet.err.contains("warning"), "{}", quiet.err);
    }
}

/// SELECT AC-1: the table of flags, variable and command.
#[test]
fn select_ac1_every_case() {
    let cases = std::fs::read(fixtures().join("cli/select-cases.json")).unwrap();
    let CValue::Arr(cases) = parse(&cases).unwrap() else { panic!() };
    assert!(cases.len() >= 18, "{}", cases.len());
    for case in cases {
        let CValue::Obj(case) = &case else { panic!() };
        let text = |k: &str| match &case[k] {
            CValue::Str(s) => Some(s.clone()),
            CValue::Null => None,
            other => panic!("{k}: {other:?}"),
        };
        let on = |k: &str| case[k] == CValue::Bool(true);
        let flags = ReservedFlags { project: text("project"), app: on("app"), ..ReservedFlags::default() };
        let got = match resolve_target(&flags, text("variable").as_deref(), on("needs_project")) {
            Ok(Target::Headless { project }) => format!("headless {project}"),
            Ok(Target::App) => "app".to_string(),
            Ok(Target::None) => "none".to_string(),
            Err(e) => e.code().to_string(),
        };
        assert_eq!(Some(got), text("expect"), "{case:?}");
    }
}

/// SELECT AC-2, AC-3: nothing is opened when no single target is named.
#[test]
fn select_ac2_ac3_nothing_is_opened_without_one_target() {
    let run = fid(Fake::default(), None, "demo run-w2 --project root:p/a.fid --app --json");
    assert_eq!((run.exit, run.log.len()), (ExitCode::Usage, 0));
    assert_eq!(run.refusal().2.as_deref(), Some("target_conflict"));

    for variable in [None, Some("")] {
        let run = fid(Fake::default(), variable, "demo run-w2 --json");
        assert_eq!((run.exit, run.log.len()), (ExitCode::Usage, 0));
        let (code, message, named) = run.refusal();
        assert_eq!((code, named.as_deref()), (ErrorCode::UsageError, Some("no_project_selected")));
        assert!(message.contains("`--project`") && message.contains("FID_PROJECT"), "{message}");
    }
    let free = || Fake { free: vec!["demo.run_r0@1"], ..Fake::default() };
    let run = fid(free(), None, "demo run-r0 --json");
    assert_eq!((run.exit, run.envelope().outcome), (ExitCode::Success, Outcome::Computed));
    assert_eq!(run.log, ["no project", "send demo.run_r0@1", "close"]);
    // A project named by the flag is used, also by a command that needs none; the variable is for
    // the commands that need one.
    let run = fid(free(), None, "demo run-r0 --project root:p/a.fid --json");
    assert_eq!(run.log[0], r#"open Handle("root:p/a.fid") Read"#);
    let run = fid(free(), Some("root:p/a.fid"), "demo run-r0 --json");
    assert_eq!((run.exit, run.log[0].as_str()), (ExitCode::Success, "no project"));

    let run = fid(Fake::default(), None, "demo run-w2 --app --json");
    let outcome = run.envelope().outcome;
    assert_eq!((run.exit, outcome, run.log.len()), (ExitCode::NotRun, Outcome::NotRun, 0));
    assert!(run.out.contains("app_not_found"), "{}", run.out);
    let run = fid(Fake::default(), None, "demo run-w2 --app --confirm-human --json");
    assert_eq!((run.exit, run.log.len()), (ExitCode::PolicyRefused, 0), "nobody is asked and nothing is opened");
    assert_eq!(run.refusal().2.as_deref(), Some("human_confirmation_failed"));
}

/// SELECT AC-4: what the program says about itself does not depend on a target.
#[test]
fn select_ac4_help_needs_no_target() {
    let plain = fid(Fake::default(), None, "demo run-w2 --help");
    assert!(plain.exit == ExitCode::Success && plain.out.contains("demo run-w2"), "{}", plain.out);
    let with_project = fid(Fake::default(), Some("root:p/a.fid"), "demo run-w2 --help");
    assert_eq!(plain.out, with_project.out);
    assert_eq!((plain.log.len(), with_project.log.len()), (0, 0));
}

/// HEADLESS REQ-001, REQ-002, REQ-004: the mode follows from the class, for every class that can
/// be sent, and the project is released after the one invocation.
#[test]
fn headless_every_class_opens_in_its_mode_and_closes() {
    for class in SideEffect::ALL {
        let name = class.as_str().to_lowercase();
        let run = fid(Fake::default(), None, &format!("demo run-{name} --project root:p/a.fid --json"));
        let mode = match class {
            SideEffect::R0 | SideEffect::R1 => "Read",
            SideEffect::M1 | SideEffect::S1 => {
                assert_eq!(run.log.len(), 0, "{class:?}");
                continue;
            }
            _ => "Write",
        };
        let opened = format!(r#"open Handle("root:p/a.fid") {mode}"#);
        assert_eq!(run.log, [opened, format!("send demo.run_{name}@1"), "close".to_string()], "{class:?}");
        assert_eq!(run.exit, ExitCode::Success);
    }
}

/// Whatever can be refused without the project is refused before it is opened.
#[test]
fn headless_a_bad_command_opens_nothing() {
    for argv in [
        "demo run-w2 --nope 1 --project root:p/a.fid --json",
        "demo read-file --file C:/a.stl --project root:p/a.fid --json",
        "demo run-r0 --dry-run --project root:p/a.fid --json",
        "demo run-w3 --nope 1 --project C:/a.fid --confirm-human --json",
    ] {
        let run = fid(Fake::default(), None, argv);
        assert_ne!(run.exit, ExitCode::Success, "{argv}");
        assert_eq!(run.log, [""; 0], "{argv}");
    }
}

/// HEADLESS AC-2 and the other refusals of the storage layer and the bus.
#[test]
fn headless_ac2_a_project_that_does_not_open() {
    let refused = |refusal: OpenError| {
        let fake = Fake { refusal: Some(refusal), ..Fake::default() };
        let run = fid(fake, None, "demo run-w2 --project root:p/a.fid --json");
        assert_eq!(run.log, [r#"open Handle("root:p/a.fid") Write"#]);
        (run.exit, run.refusal(), run.envelope())
    };
    let holder =
        Some(Holder { pid: 4242, host: "lab-pc\u{1b}[2J".to_string(), since: "2026-12-22T15:20:00Z".to_string() });
    let (exit, (code, message, named), envelope) = refused(OpenError::Locked { holder: holder.clone(), advice: None });
    assert_eq!((exit, code, named.as_deref()), (ExitCode::Failed, ErrorCode::Conflict, Some("locked")));
    assert!(message.contains("since 2026-12-22T15:20:00Z") && message.contains("AI client"), "{message}");
    assert!(message.contains(r"process 4242 on lab-pc\u{1b}[2J") && !message.contains('\u{1b}'), "{message}");
    let details =
        br#"{"bus_reason":"project_locked","cli_error":"locked","holder":{"host":"lab-pc\\u{1b}[2J","pid":4242,"since":"2026-12-22T15:20:00Z"}}"#;
    assert_eq!(envelope.error.unwrap().details, Some(parse(details).unwrap()));
    let (_, (code, message, _), _) = refused(OpenError::Locked { holder: None, advice: None });
    assert!(code == ErrorCode::Conflict && message.contains("another process"), "{message}");
    // If it cannot be seen whether the project is open, the message does not say that it is.
    let advice = Some("Look at `lock`\u{7}".to_string());
    let (_, (code, message, named), _) = refused(OpenError::Locked { holder, advice });
    assert_eq!((code, named.as_deref()), (ErrorCode::Conflict, Some("locked")));
    assert_eq!(message, r"the project is locked; nothing was run. Look at `lock`\u{7}");

    let store = OpenError::Store { code: "not_a_project".to_string(), detail: "no project\nhere".to_string() };
    let (exit, (code, message, named), envelope) = refused(store);
    assert_eq!((exit, code), (ExitCode::Failed, ErrorCode::PreconditionFailed));
    assert_eq!(named.as_deref(), Some("project_not_opened"));
    assert!(message.contains(r"no project\nhere"), "{message}");
    let Some(CValue::Obj(details)) = envelope.error.unwrap().details else { panic!() };
    assert_eq!(details["store_error"], CValue::Str("not_a_project".to_string()));

    let bus = ApiError::new("policy", "outside_root", "the handle leaves its root", ApiStage::Session).unwrap();
    let (_, (code, message, _), _) = refused(OpenError::Bus(bus));
    assert_eq!((code, message.as_str()), (ErrorCode::RootEscape, "the handle leaves its root"));
}

/// HEADLESS AC-5: a script names a project by a handle only.
#[test]
fn headless_ac5_no_raw_path_for_a_script() {
    let raw = r"C:\data\min.fid";
    let by_flag = fid(Fake::default(), None, &format!("demo run-r0 --project {raw} --json"));
    let by_variable = fid(Fake::default(), Some(raw), "demo run-r0 --json");
    for run in [by_flag, by_variable] {
        assert_eq!((run.exit, run.log.len()), (ExitCode::PolicyRefused, 0));
        let (code, message, _) = run.refusal();
        assert!(code == ErrorCode::RawPathRefused && message.contains("--project"), "{message}");
    }
}

/// HEADLESS AC-6: a person confirms first; without that nothing is opened.
#[test]
fn headless_ac6_a_person_confirms_before_the_project_is_opened() {
    let argv = r"demo run-w2 --project C:\data\min.fid --confirm-human --json";
    let run = fid(Fake { confirms: true, upgraded: true, ..Fake::default() }, None, argv);
    assert_eq!(run.exit, ExitCode::Success, "{}", run.out);
    assert_eq!(run.log, ["confirm", r#"open RawPath("C:\\data\\min.fid") Write"#, "send demo.run_w2@1", "close"]);

    let run = fid(Fake::default(), None, argv);
    assert_eq!((run.exit, run.log), (ExitCode::PolicyRefused, vec!["confirm".to_string()]));

    let run = fid(Fake::default(), None, argv);
    let (code, message, named) = run.refusal();
    assert_eq!((code, named.as_deref()), (ErrorCode::PolicyRefused, Some("human_confirmation_failed")));
    assert!(message.contains("upgrade_refused/declined") && !message.contains('\u{1b}'), "{message}");

    // Confirmed, but the session that comes back is still that of a script: nothing is sent.
    let run = fid(Fake { confirms: true, ..Fake::default() }, None, argv);
    assert_eq!((run.exit, run.log.last().map(String::as_str)), (ExitCode::PolicyRefused, Some("close")));
    assert!(!run.log.iter().any(|l| l.starts_with("send")), "{:?}", run.log);
}

/// HEADLESS REQ-009, REQ-010: a confirmation needs a project open for writing, which records it.
#[test]
fn headless_ac7_a_confirmation_needs_a_project_to_record_it() {
    let fake = || Fake { free: vec!["demo.run_r0@1"], confirms: true, upgraded: true, ..Fake::default() };
    let run = fid(fake(), None, r"demo run-r0 --project C:\data\min.fid --confirm-human --json");
    assert_eq!(run.exit, ExitCode::Success, "{}", run.out);
    assert_eq!(run.log[..2], ["confirm", r#"open RawPath("C:\\data\\min.fid") Write"#]);
    // Nobody is asked when there is nowhere to record the answer.
    let run = fid(fake(), Some("root:p/a.fid"), "demo run-r0 --confirm-human --json");
    assert_eq!((run.exit, run.log.len()), (ExitCode::Usage, 0));
    assert_eq!(run.refusal().2.as_deref(), Some("confirmation_needs_project"));
}

/// The flag changes what is checked, so it may not hide in a value.
#[test]
fn confirm_human_as_a_value_is_refused() {
    let run = fid(Fake::default(), None, "demo read-file --label --confirm-human --project root:p/a.fid --json");
    assert_eq!((run.exit, run.log.len()), (ExitCode::Usage, 0));
    assert_eq!(run.refusal().2.as_deref(), Some("ambiguous_flag"));
    let run = fid(Fake::default(), None, "demo read-file --label=--confirm-human --project root:p/a.fid --json");
    assert_eq!((run.exit, run.log.len()), (ExitCode::Success, 3));
}

/// What only a person may see stays absent until a person has confirmed, so `--confirm-human`
/// neither shows it nor asks for a confirmation.
#[test]
fn a_human_only_command_is_absent_before_the_confirmation() {
    let fake = Fake { confirms: true, upgraded: true, ..Fake::default() };
    let argv = "settings set-roots --project root:p/a.fid --confirm-human --json";
    let run = fid_over(&tree("roots-config.json"), fake, None, argv);
    assert_eq!((run.exit, run.log.len()), (ExitCode::Usage, 0));
    assert!(run.refusal().1.contains("unknown"), "{}", run.out);
    // The class alone closes nothing (D-072).
    let run = fid(Fake::default(), None, "demo run-a0 --project root:p/a.fid --json");
    assert_eq!((run.exit, run.log.len()), (ExitCode::Success, 3), "{}", run.out);
}

/// The same for a newer major that only a person may see: the answers are those of the major that
/// is visible without the flag, whatever is typed.
#[test]
fn a_human_only_major_is_absent_before_the_confirmation() {
    let mut tree = tree("cli-gate.json");
    let commands = tree.domains.get_mut("demo").unwrap();
    let file = commands.iter().find(|c| c.command_id == "demo.read_file").unwrap().majors[0].params.clone();
    let command = commands.iter_mut().find(|c| c.command_id == "demo.run_w2").unwrap();
    let mut second = command.majors[0].clone();
    second.major = 2;
    second.command_id = CommandId::parse("demo.run_w2@2").unwrap();
    second.root_config = true;
    second.params = file;
    second.params.iter_mut().for_each(|p| p.required = true);
    command.majors.push(second);

    let fake = || Fake { confirms: true, upgraded: true, ..Fake::default() };
    let run = fid_over(&tree, fake(), None, "demo run-w2 --project root:p/a.fid --confirm-human --json");
    assert_eq!(run.exit, ExitCode::Success, "{}", run.out);
    assert_eq!(run.log[2], "send demo.run_w2@1");
    for argv in ["--label x", "--major 2", "--fil x"] {
        let argv = format!("demo run-w2 {argv} --project root:p/a.fid");
        let without = fid_over(&tree, fake(), None, &format!("{argv} --json"));
        let with = fid_over(&tree, fake(), None, &format!("{argv} --confirm-human --json"));
        assert_eq!((with.exit, with.log.len()), (ExitCode::Usage, 0), "{argv}");
        assert_eq!(with.out, without.out, "{argv}");
    }
    // Help is not the answer to a command, so it reads the same too.
    let without = fid_over(&tree, fake(), None, "--help --json");
    let with = fid_over(&tree, fake(), None, "--help --json --confirm-human");
    assert_eq!((with.exit, with.log.len(), with.out), (ExitCode::Success, 0, without.out));
}

/// DISPATCH AC-15: `--project true`, meant for the parameter `project` of the command, is refused
/// as a raw path; the message says how to give the parameter. Given, it is not mentioned.
#[test]
fn dispatch_ac15_the_refused_project_may_have_been_the_parameter() {
    let mut tree = tree("cli-dispatch-collision.json");
    for command in tree.domains.values_mut().flatten().filter(|c| c.command_id == "demo.bad_flags") {
        command.majors[0].params[0].name = "project".to_string();
    }
    let refusal = |tree: &CliTree, command: &str| {
        let run = fid_over(tree, Fake::default(), None, &format!("demo {command} --project true --json"));
        assert_eq!((run.exit, run.log.len()), (ExitCode::PolicyRefused, 0));
        run.refusal().1
    };
    let message = refusal(&tree, "bad-flags");
    assert!(message.contains("the parameter `project` is given through `--params`"), "{message}");
    let message = refusal(&self::tree("cli-dispatch.json"), "show-thing");
    assert!(!message.contains("--params"), "{message}");
}
