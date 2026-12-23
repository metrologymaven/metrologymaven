//! AUTO.CLI.TARGET.APP with the real program: `fid --app` against an app over a real project, and
//! against fake servers that drop the connection.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_canon::CValue;
use fid_compose::app::{control_handler, AppSessions};
use fid_compose::{Composition, OpenedProject, ProjectRef};
use fid_ctrl::server::{Connection, Handler, Replies};
use fid_ctrl::{Config, MemoryLog, ReplyBody, Request, Server};
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const JOB: &str = "0190a3b2-0000-7000-8000-000000000007";

fn run(base: Option<&Path>, args: &[&str]) -> (i32, Envelope) {
    let mut fid = Command::new(env!("CARGO_BIN_EXE_fid"));
    fid.args(args).arg("--json").env_remove("FID_CTRL_RUNTIME_DIR").env_remove("FID_CTRL_TOKEN_FILE");
    // `--app` wins over it: a script that sets it must not work on another project by surprise.
    fid.env("FID_PROJECT", "root:nowhere/p");
    if let Some(base) = base {
        fid.env("FID_CTRL_RUNTIME_DIR", base.join("run")).env("FID_CTRL_TOKEN_FILE", base.join("profile/ctrl.token"));
    }
    let out = fid.output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    (out.status.code().unwrap(), Envelope::decode(text.trim_end().as_bytes()).unwrap_or_else(|e| panic!("{e}: {text}")))
}

fn serve(base: &Path, handler: Arc<dyn Handler>) -> Server {
    let config = Config::new("127.0.0.1", &base.join("run"), &base.join("profile/ctrl.token"));
    Server::start(config, handler, Arc::new(MemoryLog::default())).unwrap()
}

fn reason(e: &Envelope) -> String {
    text_at(e.result.as_ref().unwrap(), &["reason"]).unwrap()
}

/// AC-1, and who the app takes the command line for.
#[test]
fn ac1_a_command_runs_in_the_app_as_an_agent() {
    let base = temp_dir("app-target");
    let dir = new_project(&base);
    let (bus, guard) = Composition::workspace()
        .unwrap()
        .compose_project(OpenedProject::open(&dir, OpenMode::Write).unwrap())
        .unwrap()
        .into_parts();
    let server = serve(&base, Arc::new(control_handler(AppSessions::new(confirming_host(), bus)).unwrap()));

    let read = ["journal", "list-branches"];
    let (code, there) = run(Some(&base), &[&read[..], &["--app"]].concat());
    assert_eq!((code, there.outcome.clone()), (0, Outcome::Computed), "{there:?}");
    let (code, dry) = run(Some(&base), &["project", "create-group", "--name", "g", "--app", "--dry-run"]);
    assert_eq!((code, dry.outcome.clone()), (0, Outcome::DryRun), "{dry:?}");
    // The command line is an agent there. It may promote (D-072), once it has a branch with work on it.
    let zero = format!("sha256:{}", "0".repeat(64));
    let promote = [
        &["journal", "promote-branch", "--source", "agent/ctrl/1", "--target", "main", "--source-head", &zero][..],
        &["--target-head", &zero, "--diff", &zero, "--app"],
    ]
    .concat();
    let (_, refused) = run(Some(&base), &promote);
    assert_eq!(detail(&refused, "bus_reason").as_deref(), Some("unknown_branch"), "{refused:?}");
    // AC-4: there is no way to ask the person in front of the app, so nothing is sent.
    let before = journal_headers(&dir).len();
    let (code, refused) = run(Some(&base), &["project", "create-group", "--name", "g", "--app", "--confirm-human"]);
    assert_eq!(code, 3, "{refused:?}");
    assert!(refused.error.unwrap().message.contains("human_confirmation_failed"));
    assert_eq!(journal_headers(&dir).len(), before);

    let (code, made) = run(Some(&base), &["project", "create-group", "--name", "g", "--app"]);
    assert_eq!((code, made.outcome.clone()), (0, Outcome::Committed), "{made:?}");
    server.stop().unwrap();
    drop(guard);
    let headers = journal_headers(&dir);
    let last = headers.last().unwrap();
    assert_eq!(text_at(last, &["principal", "kind"]).unwrap(), "agent");
    assert!(text_at(last, &["branch"]).unwrap().starts_with("agent/ctrl/"));
    assert!(headers.iter().all(|h| text_at(h, &["branch"]).unwrap() != "main"), "nothing reached main");

    // The same read headless gives the same envelope, but for what the agent did since.
    let base = temp_dir("app-target-headless");
    new_project(&base);
    let mut host = host(plain_host(), fid_bus_api::PortKind::Cli, roots("projects", "export", &base));
    host.open_project(ProjectRef::Handle("root:projects/p".into()), OpenMode::Read).unwrap();
    let mut t = tracker(host.into_transport());
    let here = send(&mut t, "journal.list_branches@1", obj(&[]));
    drop(t);
    assert_eq!(here.encode().unwrap(), there.encode().unwrap());
}

/// The control channel is an agent. It makes and lists projects, seals the open one and checks others, as
/// everybody does (REQ-014); the app stays in its project. Only the copy is not there for it yet.
#[test]
fn the_control_channel_makes_and_lists_projects() {
    let base = temp_dir("app-lifecycle");
    let dir = new_project(&base);
    let project = OpenedProject::open(&dir, OpenMode::Write).unwrap();
    let app = Composition::workspace().unwrap().with_roots(roots("projects", "export", dir.parent().unwrap()));
    let (bus, _guard) = app.compose_project(project).unwrap().into_parts();
    let server = serve(&base, Arc::new(control_handler(AppSessions::new(confirming_host(), bus)).unwrap()));
    let entries = journal_headers(&dir).len();
    let project = |args: &[&str]| run(Some(&base), &[&["project"][..], args, &["--app"]].concat());
    let (code, made) = project(&["create-project", "--target", "root:projects/new", "--label", "New"]);
    assert_eq!((code, made.outcome), (0, Outcome::Committed), "{:?}", made.error);
    let new = journal_headers(&dir.with_file_name("new"));
    assert!(new.iter().all(|e| text_at(e, &["principal", "kind"]).as_deref() == Some("agent")), "{new:?}");
    assert_eq!(project(&["list-projects"]).0, 0);
    let (code, closed) = project(&["close-project"]);
    assert_eq!((code, closed.outcome), (0, Outcome::Computed), "{:?}", closed.error);
    // The bus of the app hides the command, and the program says of a hidden one that it knows none.
    let (code, refused) = project(&["save-project-as", "--target", "root:projects/copy"]);
    let unknown = "unknown command `project save-project-as`; `fid project --help` lists the commands of `project`";
    assert_eq!((code, refused.error.unwrap().message.as_str()), (2, unknown));
    assert!(!dir.with_file_name("copy").exists());
    assert_eq!(journal_headers(&dir).len(), entries, "the open project got no entry");
    // The project is still open.
    let (code, made) = run(Some(&base), &["project", "create-group", "--name", "g", "--app"]);
    assert_eq!((code, made.outcome.clone()), (0, Outcome::Committed), "{made:?}");
    server.stop().unwrap();
}

#[test]
fn ac2_without_an_app_nothing_runs() {
    let base = temp_dir("app-target-none");
    // A place where apps have announced themselves, with none there now.
    serve(&base, Arc::new(Fake { says: Says::Nothing, manifest: None, got: sync_channel(1).0, held: Arc::default() }))
        .stop()
        .unwrap();
    // A debug build needs seconds to start; the 6 s are for looking for the app.
    let start = Instant::now();
    assert_eq!(run(None, &["project", "create-group", "--name", "g", "--app", "--confirm-human"]).0, 3);
    let starting = start.elapsed();
    for app in [None, Some(base.as_path())] {
        let start = Instant::now();
        let (code, e) = run(app, &["project", "create-group", "--name", "g", "--app"]);
        assert_eq!((code, e.outcome.clone()), (6, Outcome::NotRun));
        assert_eq!(reason(&e), "app_not_found");
        assert!(start.elapsed() < 2 * starting + Duration::from_secs(6));
    }
}

/// What the fake app says to a command before the test stops it.
#[derive(Clone, Copy, PartialEq)]
enum Says {
    Nothing,
    Accepted,
    Refused,
}

struct Fake {
    says: Says,
    manifest: Option<String>,
    got: SyncSender<String>,
    held: Arc<Mutex<Vec<Replies>>>,
}

struct Line(Says, SyncSender<String>, Arc<Mutex<Vec<Replies>>>);

impl Handler for Fake {
    fn handle(&self, _: &Request) -> ReplyBody {
        panic!("every request goes to the connection")
    }
    fn connect(&self, _over: &Arc<AtomicBool>) -> Option<Box<dyn Connection>> {
        Some(Box::new(Line(self.says, self.got.clone(), Arc::clone(&self.held))))
    }
    fn manifest_digest(&self) -> Option<String> {
        self.manifest.clone()
    }
}

impl Connection for Line {
    fn request(&mut self, req: Request, replies: Replies) {
        let accepted = obj(&[("job", CValue::Str(JOB.into())), ("kind", CValue::Str("accepted".into()))]);
        let event = match self.0 {
            Says::Nothing => None,
            Says::Accepted => Some(accepted),
            Says::Refused => Some(fid_ctrl::msg::coded_error_event("unknown_op", "no")),
        };
        if let Some(event) = event {
            replies.send(ReplyBody::Event(event)).unwrap();
        }
        self.2.lock().unwrap().push(replies);
        self.1.send(req.op.as_str().to_string()).unwrap();
    }
}

/// AC-3: the connection drops after the acceptance, and before it, when the app may have run the
/// command all the same; and an app that refuses the request has not run it.
#[test]
fn ac3_a_dropped_connection_is_reported_as_it_is() {
    let surface = fid_compose::mcp::workspace_surface().unwrap();
    for (says, name, code, outcome) in [
        (Says::Accepted, "accepted", 7, Outcome::NoReply),
        (Says::Nothing, "silent", 7, Outcome::NoReply),
        (Says::Refused, "refused", 6, Outcome::NotRun),
    ] {
        let base = temp_dir(&format!("app-target-{name}"));
        let (got, seen) = sync_channel(4);
        let manifest = Some(surface.manifest_digest().to_string());
        let server = serve(&base, Arc::new(Fake { says, manifest, got, held: Arc::default() }));
        let asked = {
            let base = base.clone();
            std::thread::spawn(move || run(Some(&base), &["project", "create-group", "--name", "g", "--app"]))
        };
        // The program is started for this, and how long that takes on a busy computer says nothing. Either the command
        // arrives or the program ends without having sent it.
        let command = loop {
            match seen.recv_timeout(Duration::from_millis(100)) {
                Ok(command) => break command,
                Err(_) if asked.is_finished() => panic!("nothing was sent: {:?}", asked.join().unwrap()),
                Err(_) => {}
            }
        };
        assert_eq!(command, "command.execute");
        server.stop().unwrap();
        let (exit, e) = asked.join().unwrap();
        assert_eq!((exit, e.outcome.clone()), (code, outcome), "{e:?}");
        assert_eq!(e.job_id.as_deref(), (says == Says::Accepted).then_some(JOB));
    }
}

/// An app of another version could understand the command that was typed as another one.
#[test]
fn an_app_with_another_manifest_gets_nothing() {
    for manifest in [None, Some(format!("sha256:{}", "ab".repeat(32)))] {
        let base = temp_dir("app-target-other");
        let (got, seen) = sync_channel(4);
        let server = serve(&base, Arc::new(Fake { says: Says::Accepted, manifest, got, held: Arc::default() }));
        let (code, e) = run(Some(&base), &["project", "create-group", "--name", "g", "--app"]);
        assert_eq!((code, reason(&e).as_str()), (6, "manifest_mismatch"));
        assert!(seen.try_recv().is_err());
        server.stop().unwrap();
    }
}

/// A command that panics while it holds the source of new IDs, for which any command without a handler
/// serves.
struct Panics(fid_project_cmd::SharedSource);

impl fid_bus::handler::Handler for Panics {
    fn run(
        &self,
        _: &dyn fid_bus::handler::StateView,
        _: &fid_bus::handler::ValidParams,
        _: &fid_bus::handler::HandlerCtx,
    ) -> Result<Vec<fid_bus::handler::Event>, fid_bus::handler::HandlerError> {
        let _ids = self.0.lock().unwrap();
        panic!("injected");
    }
}

/// A panic in one command must not stop every other one that makes an ID, for this client or the next.
#[test]
fn a_panic_does_not_keep_others_from_making_ids() {
    const PANICS: &str = "stats.list_dataset@1";
    let base = temp_dir("app-panic");
    let dir = new_project(&base);
    let mut sources = fid_compose::HANDLER_SOURCES.to_vec();
    sources.push(fid_compose::HandlerSource {
        krate: "panics",
        project: |set, parts| {
            let def = fid_compose::workspace_defs()?.into_iter().find(|d| d.id == "stats.list_dataset").unwrap();
            set.register(def, Box::new(Panics(Arc::clone(&parts.ids))))
        },
        free: None,
    });
    let unwired = fid_compose::unwired_list().into_iter().filter(|(id, _)| id != PANICS).collect();
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let composition = Composition::new(fid_compose::workspace_defs().unwrap(), catalogue, sources, unwired).unwrap();
    let project = OpenedProject::open(&dir, OpenMode::Write).unwrap();
    let (bus, _guard) = composition.compose_project(project).unwrap().into_parts();
    let server = serve(&base, Arc::new(control_handler(AppSessions::new(confirming_host(), bus)).unwrap()));
    let group = |name: &str| run(Some(&base), &["project", "create-group", "--name", name, "--app"]).1;
    assert_eq!(group("before").outcome, Outcome::Committed);
    let (code, broken) = run(Some(&base), &["stats", "list-dataset", "--app"]);
    assert_ne!(code, 0, "{broken:?}");
    // Each call of the program is a client of its own.
    for name in ["one", "two"] {
        let made = group(name);
        assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    }
    server.stop().unwrap();
}
