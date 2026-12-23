//! The worker process of `journal.replay_verify@1` (spec node `CORE.RPL.EXEC.VERIFY`).
//!
//! The replay runs in a process of its own: `fid replay-worker`. It gets its task as one JSON document
//! on standard input and gives the report on standard output. It opens the project for reading only,
//! has none of the caller's environment and settings, and on Linux no network if the system lets a user
//! make an empty network namespace. Whatever happens to it, the project and the caller are not touched.
//!
//! The caller keeps the standard input open. When that ends, the caller is gone, and the worker stops,
//! as it does when its time is over.

use super::replay::{Mode, Replayer};
use super::*;
use fid_bus::handler::{CancelSource, CancelToken};
use fid_journal_cmd::ReplayQuery;
use std::io::{BufRead, Read, Write};
use std::process::{Child, Command, ExitStatus, Stdio};

/// The first argument of the worker process. It is no command and in no help.
pub const REPLAY_WORKER: &str = "replay-worker";
/// Most bytes of a task.
const MAX_TASK: u64 = 1 << 20;
/// Most bytes of a report.
const MAX_REPORT: u64 = 64 << 20;
/// The time that one verification may take.
const BUDGET: Duration = Duration::from_secs(3600);
/// How often the caller looks at the worker and at the cancellation.
const POLL: Duration = Duration::from_millis(20);
/// How long a worker may take to end after its report.
const LAST: Duration = Duration::from_secs(10);
/// Makes a process without a network, on Linux.
const UNSHARE: &str = "/usr/bin/unshare";
/// Its exit code when it cannot. The worker itself never ends with it.
const UNSHARE_FAILED: i32 = 1;

/// How the folder of a replay begins, which the worker deletes when its caller is gone.
pub(super) const SCRATCH: &str = "fid-replay-";

fn failed(why: impl fmt::Display) -> BusError {
    BusError::Internal(InternalReason::Storage, Detail::new(&format!("the verifier: {why}")))
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

/// The task: the project, how to open it, and what to replay.
fn task(root: &Path, immutable: bool, scratch: &Path, query: &ReplayQuery) -> Result<Vec<u8>, BusError> {
    let root = root.to_str().ok_or_else(|| failed("the path of the project is not Unicode"))?;
    let scratch = scratch.to_str().ok_or_else(|| failed("the path of the scratch folder is not Unicode"))?;
    let mut o = BTreeMap::from([
        ("immutable".to_string(), CValue::Bool(immutable)),
        ("project".to_string(), text(root)),
        ("scratch".to_string(), text(scratch)),
    ]);
    let optional = [
        ("branch", query.branch.clone()),
        ("from_seq", query.from_seq.map(|n| n.to_string())),
        ("to_seq", query.to_seq.map(|n| n.to_string())),
        ("trusted_head", query.trusted_head.map(|d| d.to_string())),
        ("kernel", query.kernel.map(|d| d.to_string())),
    ];
    for (key, value) in optional {
        if let Some(value) = value {
            o.insert(key.to_string(), CValue::Str(value));
        }
    }
    to_canonical_bytes(&CValue::Obj(o)).map_err(failed)
}

/// The project, whether its folder can only be read, the scratch folder and what to replay.
type Task = (PathBuf, bool, PathBuf, ReplayQuery);

fn read_task(bytes: &[u8]) -> Option<Task> {
    let CValue::Obj(o) = parse_with_limits(bytes, MAX_TASK as usize, 4).ok()? else { return None };
    let get = |key: &str| match o.get(key) {
        None => Some(None),
        Some(CValue::Str(s)) => Some(Some(s.as_str())),
        Some(_) => None,
    };
    let number = |key: &str| get(key)?.map(|s| s.parse().ok()).map_or(Some(None), |n: Option<u64>| n.map(Some));
    let digest =
        |key: &str| get(key)?.map(|s| fid_types::Digest::parse(s).ok()).map_or(Some(None), |d: Option<_>| d.map(Some));
    let query = ReplayQuery {
        branch: get("branch")?.map(str::to_string),
        from_seq: number("from_seq")?,
        to_seq: number("to_seq")?,
        trusted_head: digest("trusted_head")?,
        kernel: digest("kernel")?,
    };
    let Some(CValue::Bool(immutable)) = o.get("immutable") else { return None };
    Some((PathBuf::from(get("project")??), *immutable, PathBuf::from(get("scratch")??), query))
}

// ------------------------------------------------------------------ the caller

/// Ends the worker when its caller goes on, however that happens.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        // It has ended already, or nobody waits for it any more.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What a run of the worker gave.
enum Ran {
    Report(Vec<u8>),
    /// The process ended with this code and without a report.
    Failed(Option<i32>),
}

/// Runs the worker on `task`.
fn run(mut command: Command, task: &[u8], cancel: &CancelToken) -> Result<Ran, BusError> {
    command.env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    // Where its scratch project goes, and what a process of Windows needs to start.
    for key in ["TMPDIR", "TEMP", "TMP", "SystemRoot"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let mut child = Running(command.spawn().map_err(failed)?);
    let (Some(mut stdin), Some(stdout)) = (child.0.stdin.take(), child.0.stdout.take()) else {
        return Err(failed("the worker has no pipes"));
    };
    let reader = std::thread::Builder::new()
        .name("replay-worker".to_string())
        .spawn(move || {
            let mut out = Vec::new();
            stdout.take(MAX_REPORT + 1).read_to_end(&mut out).map(|_| out)
        })
        .map_err(failed)?;
    // A worker that ends early closes its end; its status then tells. The pipe stays open until this
    // process is done with the worker, or is gone.
    let _ = stdin.write_all(task).and_then(|()| stdin.write_all(b"\n")).and_then(|()| stdin.flush());
    let mut end = Instant::now() + BUDGET;
    let status: Option<ExitStatus> = loop {
        if let Some(status) = child.0.try_wait().map_err(failed)? {
            break Some(status);
        }
        if cancel.is_cancelled() || Instant::now() >= end {
            break None;
        }
        if reader.is_finished() {
            // Its output is complete, or too long and nobody reads on. It has a while to end by itself.
            end = end.min(Instant::now() + LAST);
        }
        std::thread::sleep(POLL);
    };
    drop(child);
    drop(stdin);
    let out = reader.join().map_err(|_| failed("reading the report"))?.map_err(failed)?;
    let whole = status.is_some_and(|s| s.success()) && out.len() as u64 <= MAX_REPORT;
    Ok(if whole { Ran::Report(out) } else { Ran::Failed(status.and_then(|s| s.code())) })
}

impl Replayer {
    /// [`Replayer::replay`] of `query` in a worker process.
    pub(super) fn verify(&self, query: &ReplayQuery, cancel: &CancelToken) -> Result<CValue, BusError> {
        let program = self.composition.verifier.as_ref().ok_or_else(|| {
            let why = "this program has no verifier; use `fid journal replay-verify`";
            BusError::Precondition(PreconditionReason::CapabilityMissing, Detail::new(why))
        })?;
        let span = self.span(query)?;
        let store = &self.past.store;
        // The worker may be stopped at any moment, so its folder belongs to this process.
        let scratch = super::replay::scratch_dir(self.scratch.as_deref()).map_err(failed)?;
        let task = task(store.location().root(), store.is_immutable(), scratch.path(), query)?;
        let mut sandboxed = Command::new(UNSHARE);
        sandboxed.args(["--user", "--map-root-user", "--net", "--"]).arg(program.as_path()).arg(REPLAY_WORKER);
        let mut plain = Command::new(program.as_path());
        plain.arg(REPLAY_WORKER);
        let mut ran = Ran::Failed(Some(UNSHARE_FAILED));
        if cfg!(target_os = "linux") && Path::new(UNSHARE).is_file() {
            ran = run(sandboxed, &task, cancel)?;
        }
        // The system may not let a user do that. The report says which one it was.
        if matches!(ran, Ran::Failed(Some(UNSHARE_FAILED))) && !cancel.is_cancelled() {
            ran = run(plain, &task, cancel)?;
        }
        if let Ran::Report(bytes) = ran {
            if let Ok(mut report) = parse_with_limits(&bytes, MAX_REPORT as usize, MAX_DEPTH) {
                // The worker does not know under which profile this process runs, nor as which version.
                if let CValue::Obj(o) = &mut report {
                    if let Some(CValue::Obj(mut said)) = o.remove("program") {
                        let recorded = said.remove("recorded").unwrap_or(CValue::Arr(Vec::new()));
                        let used = &self.composition.free.version;
                        o.insert("program".to_string(), super::replay::program(recorded, used));
                    }
                    if let Some(CValue::Obj(mut said)) = o.remove("profile") {
                        let recorded = said.remove("recorded").unwrap_or(CValue::Arr(Vec::new()));
                        o.insert("profile".to_string(), super::replay::profile(recorded, self.composition.profile));
                    }
                }
                return Ok(report);
            }
        }
        let cancelled = cancel.is_cancelled();
        let why = if cancelled {
            "resource: the replay was cancelled"
        } else {
            "not checked: the process that verifies ended without a report"
        };
        self.refuse(Mode::Verify { no_network: false }, &span, query, why, cancelled, super::proof::Proof::none(why))
    }
}

// ------------------------------------------------------------------ the worker

struct Folder {
    path: PathBuf,
    id: fid_store::layout::FolderId,
    read_only: bool,
}

impl fid_store::layout::VerifiedFolder for Folder {
    fn folder_path(&self) -> &Path {
        &self.path
    }

    fn folder_id(&self) -> fid_store::layout::FolderId {
        self.id
    }

    fn read_only(&self) -> bool {
        self.read_only
    }
}

fn open(path: PathBuf, read_only: bool) -> Result<Store, String> {
    let (location, _) = ProjectLocation::open(&path, OpenMode::Read).map_err(|e| e.to_string())?;
    let id = location.folder_id().map_err(|e| e.to_string())?;
    let path = location.root().to_path_buf();
    Store::open_at(&Folder { path, id, read_only }, OpenMode::Read).map_err(|e| e.to_string())
}

/// The exit code of a worker that is stopped in the middle of a command.
const LEFT: i32 = 3;

/// Deletes the folder that the caller has made for this worker and cannot delete any more.
fn forsake(folder: &Path) {
    if folder.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(SCRATCH)) {
        // A command that does not stop may still write there. It may also be gone already, and nobody is
        // left to hear of a failure.
        for _ in 0..10 {
            if std::fs::remove_dir_all(folder).is_ok() || !folder.exists() {
                return;
            }
            std::thread::sleep(POLL);
        }
    }
}

/// Whether this process has no way to a network: Linux shows no interface but the loopback.
fn no_network() -> bool {
    let Ok(devices) = std::fs::read_to_string("/proc/self/net/dev") else { return false };
    let mut names = devices.lines().filter_map(|l| l.split_once(':')).map(|(name, _)| name.trim());
    names.all(|name| name == "lo")
}

/// Sets `source` once `input` ends, which says that the caller is gone, or after `budget`. If the process
/// has not ended [`LAST`] later, because a command does not stop, `end` ends it.
fn watch(
    mut input: impl Read + Send + 'static,
    source: Arc<CancelSource>,
    budget: Duration,
    end: impl FnOnce() + Send + 'static,
) -> std::io::Result<()> {
    let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = Arc::clone(&gone);
    std::thread::Builder::new().name("caller".to_string()).spawn(move || {
        let _ = std::io::copy(&mut input, &mut std::io::sink());
        seen.store(true, std::sync::atomic::Ordering::Release);
    })?;
    std::thread::Builder::new().name("limit".to_string()).spawn(move || {
        let limit = Instant::now() + budget;
        while !gone.load(std::sync::atomic::Ordering::Acquire) && Instant::now() < limit {
            std::thread::sleep(POLL);
        }
        source.cancel();
        std::thread::sleep(LAST);
        end();
    })?;
    Ok(())
}

/// The whole worker process: reads a task, one line, from `input` and writes its report to `output`. An
/// error ends the process with a failure, and its caller then reports that nothing was checked.
/// It is for a process of its own: it may end it.
pub fn replay_worker(input: impl Read + Send + 'static, output: &mut dyn Write) -> Result<(), String> {
    let mut input = std::io::BufReader::new(input);
    let mut bytes = Vec::new();
    input.by_ref().take(MAX_TASK + 1).read_until(b'\n', &mut bytes).map_err(|e| e.to_string())?;
    let task = read_task(&bytes).ok_or("the task is malformed")?;
    let scratch = task.2.clone();
    let done = work(task, input, output);
    if done.is_err() {
        // The caller may be gone. If it is not, it needs the folder no more.
        forsake(&scratch);
    }
    done
}

fn work(
    (path, immutable, scratch, query): Task,
    input: impl Read + Send + 'static,
    output: &mut dyn Write,
) -> Result<(), String> {
    let source = Arc::new(CancelSource::new());
    let folder = scratch.clone();
    watch(input, Arc::clone(&source), BUDGET, move || {
        forsake(&folder);
        std::process::exit(LEFT);
    })
    .map_err(|e| e.to_string())?;
    let store = open(path, immutable)?;
    let composition = Composition::workspace().map_err(|e| e.to_string())?;
    let mut replayer = Replayer::of(composition, Arc::new(store));
    replayer.scratch = Some(scratch);
    let mode = Mode::Verify { no_network: no_network() };
    let report = replayer.replay_in(mode, &query, &source.token()).map_err(|e| e.to_string())?;
    if source.is_cancelled() {
        // Nobody reads it: the caller is gone, or has given up at the same limit.
        return Err("the caller is gone, or the time is over".to_string());
    }
    let bytes = to_canonical_bytes(&report).map_err(|e| e.to_string())?;
    output.write_all(&bytes).and_then(|()| output.flush()).map_err(|e| e.to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_task_is_read_as_it_was_written() {
        let digest = fid_types::Digest::from_bytes([7; 32]);
        let whole = ReplayQuery {
            branch: Some("main".to_string()),
            from_seq: Some(3),
            to_seq: Some(u64::MAX),
            trusted_head: Some(digest),
            kernel: Some(digest),
        };
        let least = ReplayQuery { branch: None, from_seq: None, to_seq: None, trusted_head: None, kernel: None };
        for query in [whole, least] {
            let bytes = task(Path::new("/a/b"), true, Path::new("/c"), &query).unwrap();
            assert_eq!(read_task(&bytes), Some((PathBuf::from("/a/b"), true, PathBuf::from("/c"), query)));
        }
        for bad in
            [&b"{}"[..], b"[]", br#"{"branch":"main","immutable":true,"project":"/a","scratch":"/c","from_seq":"x"}"#]
        {
            assert_eq!(read_task(bad), None);
        }
    }

    /// A worker that is stopped leaves nothing, and the report says that it was stopped.
    #[cfg(unix)]
    #[test]
    fn a_cancelled_verification_says_so_and_leaves_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let base = tempfile::tempdir().unwrap();
        drop(Store::create(&base.path().join("p")).unwrap());
        let (location, lock) = ProjectLocation::open(&base.path().join("p"), OpenMode::Write).unwrap();
        let journal = Journal::open(location, lock.unwrap(), RECORD_STREAM).unwrap();
        let header = fid_journal::EntryDraft {
            stream: RECORD_STREAM.into(),
            branch: WORKING_BRANCH.into(),
            logical_parent: None,
            time: host_time(),
            principal: fid_journal::PrincipalDraft {
                kind: fid_types::PrincipalKind::System,
                identity: text("fid"),
                on_behalf_of: None,
            },
            ai_assistance: fid_journal::AiAssistance::None,
            manifests: Manifests { registry: Digest([1; 32]), kernel: NO_KERNEL_MANIFEST, kernel_state: None },
            reason: None,
            human_assertion: None,
            agent_coedited: false,
            promoted: None,
            body: fid_journal::DraftBody::SessionHeader(fid_journal::SessionInfo {
                session_id: "s".into(),
                app_version: "1".into(),
                profile_digest: None,
            }),
        };
        journal.append(AppendRequest::new(header)).unwrap();
        drop(journal);
        // It fills its folder and never ends.
        let program = base.path().join("slow");
        let script = "#!/bin/sh\nread -r task\ndir=${task#*\\\"scratch\\\":\\\"}\necho x > \"${dir%%\\\"*}/copy\"\nexec sleep 60\n";
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut composition = Composition::workspace().unwrap();
        composition.set_verifier(program);
        let store = Arc::new(open(base.path().join("p"), false).unwrap());
        let scratch = base.path().join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        let mut replayer = Replayer::of(composition, store);
        replayer.scratch = Some(scratch.clone());
        let source = CancelSource::new();
        let token = source.token();
        let copies =
            || std::fs::read_dir(&scratch).unwrap().map(|d| d.unwrap().path().join("copy")).any(|f| f.exists());
        let query = ReplayQuery { branch: None, from_seq: None, to_seq: None, trusted_head: None, kernel: None };
        let report = std::thread::scope(|s| {
            let run = s.spawn(|| replayer.verify(&query, &token));
            let begun = Instant::now();
            while !copies() {
                assert!(begun.elapsed() < Duration::from_secs(20), "the worker has not begun");
                std::thread::sleep(POLL);
            }
            source.cancel();
            run.join().unwrap().unwrap()
        });
        let CValue::Obj(report) = report else { panic!() };
        assert_eq!(report["cancelled"], CValue::Bool(true));
        assert_eq!(report["aggregate"], text("NOT_REPLAYABLE"));
        assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);
    }

    /// The worker is told to stop when its caller is gone or its time is over, and is ended if it does not.
    #[test]
    fn a_worker_stops_without_its_caller() {
        let (here, there) = std::io::pipe().unwrap();
        let source = Arc::new(CancelSource::new());
        watch(here, Arc::clone(&source), Duration::from_secs(600), || {}).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!source.is_cancelled());
        drop(there);
        let begun = Instant::now();
        while !source.is_cancelled() {
            assert!(begun.elapsed() < Duration::from_secs(10));
            std::thread::sleep(POLL);
        }
        let (here, _there) = std::io::pipe().unwrap();
        let source = Arc::new(CancelSource::new());
        let (ended, end) = std::sync::mpsc::channel();
        watch(here, Arc::clone(&source), Duration::from_millis(50), move || ended.send(()).unwrap()).unwrap();
        end.recv_timeout(LAST + Duration::from_secs(20)).unwrap();
        assert!(source.is_cancelled());
    }
}
