//! The worker process of `journal.replay_verify@1` (spec node `CORE.RPL.EXEC.VERIFY`).
//!
//! The replay runs in a process of its own: `fid replay-worker`. It gets its task as one JSON document
//! on standard input and gives the report on standard output. It opens the project for reading only,
//! has none of the caller's environment and settings, and on Linux no network if the system lets a user
//! make an empty network namespace. Whatever happens to it, the project and the caller are not touched.

use super::replay::{Mode, Replayer};
use super::*;
use fid_bus::handler::{CancelSource, CancelToken};
use fid_journal_cmd::ReplayQuery;
use std::io::{Read, Write};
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
/// Makes a process without a network, on Linux.
const UNSHARE: &str = "/usr/bin/unshare";
/// Its exit code when it cannot. The worker itself never ends with it.
const UNSHARE_FAILED: i32 = 1;

fn failed(why: impl fmt::Display) -> BusError {
    BusError::Internal(InternalReason::Storage, Detail::new(&format!("the verifier: {why}")))
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

/// The task: the project, how to open it, and what to replay.
fn task(root: &Path, immutable: bool, query: &ReplayQuery) -> Result<Vec<u8>, BusError> {
    let root = root.to_str().ok_or_else(|| failed("the path of the project is not Unicode"))?;
    let mut o = BTreeMap::from([
        ("branch".to_string(), text(&query.branch)),
        ("immutable".to_string(), CValue::Bool(immutable)),
        ("project".to_string(), text(root)),
    ]);
    let optional = [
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

fn read_task(bytes: &[u8]) -> Option<(PathBuf, bool, ReplayQuery)> {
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
        branch: get("branch")??.to_string(),
        from_seq: number("from_seq")?,
        to_seq: number("to_seq")?,
        trusted_head: digest("trusted_head")?,
        kernel: digest("kernel")?,
    };
    let Some(CValue::Bool(immutable)) = o.get("immutable") else { return None };
    Some((PathBuf::from(get("project")??), *immutable, query))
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
    // A worker that ends early closes its end; its status then tells.
    let _ = stdin.write_all(task);
    drop(stdin);
    let end = Instant::now() + BUDGET;
    let status: Option<ExitStatus> = loop {
        if let Some(status) = child.0.try_wait().map_err(failed)? {
            break Some(status);
        }
        if cancel.is_cancelled() || Instant::now() >= end || reader.is_finished() {
            // Its output is complete or too long. Give it a moment to end by itself.
            std::thread::sleep(POLL);
            break child.0.try_wait().map_err(failed)?;
        }
        std::thread::sleep(POLL);
    };
    drop(child);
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
        let query = ReplayQuery { from_seq: Some(span.from_seq), to_seq: Some(span.to_seq), ..query.clone() };
        let store = &self.past.store;
        let task = task(store.location().root(), store.is_immutable(), &query)?;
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
            if let Ok(report) = parse_with_limits(&bytes, MAX_REPORT as usize, MAX_DEPTH) {
                return Ok(report);
            }
        }
        let why = if cancel.is_cancelled() {
            "resource: the replay was cancelled"
        } else {
            "resource: the worker ended without a report"
        };
        self.refuse(Mode::Verify { no_network: false }, &span, &query, why)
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

/// Whether this process has no way to a network: Linux shows no interface but the loopback.
fn no_network() -> bool {
    let Ok(devices) = std::fs::read_to_string("/proc/self/net/dev") else { return false };
    let mut names = devices.lines().filter_map(|l| l.split_once(':')).map(|(name, _)| name.trim());
    names.all(|name| name == "lo")
}

/// The whole worker process: reads a task from `input` and writes its report to `output`. An error
/// ends the process with a failure, and its caller then reports that nothing was checked.
pub fn replay_worker(input: &mut dyn Read, output: &mut dyn Write) -> Result<(), String> {
    let mut bytes = Vec::new();
    input.take(MAX_TASK + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let (path, immutable, query) = read_task(&bytes).ok_or("the task is malformed")?;
    let store = open(path, immutable)?;
    let composition = Composition::workspace().map_err(|e| e.to_string())?;
    let replayer = Replayer::of(composition, Arc::new(store)).map_err(|e| e.to_string())?;
    let mode = Mode::Verify { no_network: no_network() };
    // Whoever cancels ends the process.
    let source = CancelSource::new();
    let report = replayer.replay_in(mode, &query, &source.token()).map_err(|e| e.to_string())?;
    let bytes = to_canonical_bytes(&report).map_err(|e| e.to_string())?;
    output.write_all(&bytes).and_then(|()| output.flush()).map_err(|e| e.to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_task_is_read_as_it_was_written() {
        let digest = fid_types::Digest::from_bytes([7; 32]);
        let whole = ReplayQuery {
            branch: "main".to_string(),
            from_seq: Some(3),
            to_seq: Some(u64::MAX),
            trusted_head: Some(digest),
            kernel: Some(digest),
        };
        let least = ReplayQuery { from_seq: None, to_seq: None, trusted_head: None, kernel: None, ..whole.clone() };
        for query in [whole, least] {
            let bytes = task(Path::new("/a/b"), true, &query).unwrap();
            assert_eq!(read_task(&bytes), Some((PathBuf::from("/a/b"), true, query)));
        }
        for bad in [&b"{}"[..], b"[]", br#"{"branch":"main","immutable":true,"project":"/a","from_seq":"x"}"#] {
            assert_eq!(read_task(bad), None);
        }
    }
}
