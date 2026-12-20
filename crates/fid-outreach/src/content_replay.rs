//! Cross-version replay of published journals (OUTR.CONTENT.REPRO.RUN).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::unreachable
)]
use crate::{
    cli_util::Args,
    content_check::*,
    site::{build, import},
};
use fid_canon::CValue as V;
use std::{
    ffi::OsStr,
    io::{Read, Seek},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Capture output in a disposable file so the child can never block on a full pipe.
pub(crate) fn process(cmd: &mut Command, timeout: Duration, limit: u64) -> Result<Vec<u8>, String> {
    let fail = |_: std::io::Error| "replay_failed".to_string();
    let mut output = tempfile::tempfile().map_err(fail)?;
    cmd.env_clear().stdin(Stdio::null()).stderr(Stdio::null()).stdout(output.try_clone().map_err(fail)?);
    for key in ["PATH", "HOME", "TMPDIR"] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    let start = Instant::now();
    let mut child = cmd.spawn().map_err(fail)?;
    loop {
        let error = match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return Err("replay_failed".into());
                }
                break;
            }
            Err(_) => "replay_failed",
            _ if start.elapsed() >= timeout => "timeout",
            _ if output.metadata().is_ok_and(|m| m.len() > limit) => "report_invalid",
            _ => {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
        };
        let _ = child.kill();
        let _ = child.wait();
        return Err(error.into());
    }
    output.rewind().map_err(fail)?;
    let mut bytes = vec![];
    output.take(limit + 1).read_to_end(&mut bytes).map_err(fail)?;
    if bytes.len() as u64 > limit {
        return Err("report_invalid".into());
    }
    Ok(bytes)
}

pub(crate) fn current(s: &str) -> bool {
    matches!(s, "IDENTICAL" | "EQUIVALENT")
}
pub(crate) fn known(s: &str) -> bool {
    current(s) || matches!(s, "DIVERGENT" | "NOT_REPLAYABLE")
}
struct Replay {
    outcome: String,
    reason: String,
    sha: String,
}
impl Replay {
    fn failed(reason: &str) -> Self {
        Self { outcome: "NOT_REPLAYABLE".into(), reason: reason.into(), sha: String::new() }
    }
}
fn replay(fid: &Path, project: &Path, journal: &Path, timeout: Duration) -> Result<Replay, String> {
    let mut command = Command::new(fid);
    for arg in include_str!("../replay.args").split_ascii_whitespace() {
        command.arg(match arg {
            "{project}" => project.as_os_str(),
            "{journal}" => journal.as_os_str(),
            s => OsStr::new(s),
        });
    }
    let data = process(&mut command, timeout, 100_000_000)?;
    let value = fid_canon::parse_with_limits(&data, 100_000_000, 64).map_err(|_| "report_invalid")?;
    let outcome = attr(&value, "outcome").filter(|s| known(s)).ok_or("report_invalid")?;
    let reason = attr(&value, "reason").or_else(|| attr(&value, "first_divergence")).unwrap_or(if current(outcome) {
        ""
    } else {
        outcome
    });
    Ok(Replay {
        outcome: outcome.into(),
        reason: reason.chars().take(4096).collect(),
        sha: import::hash_bytes(&data).to_string().trim_start_matches("sha256:").into(),
    })
}
/// Also used by the demonstration kit verifier.
pub fn run(fid: &Path, project: &Path, journal: &Path, timeout: Duration) -> Result<String, String> {
    replay(fid, project, journal, timeout).map(|r| r.outcome)
}
pub(crate) fn execute(args: &[String]) -> Result<u8, String> {
    let a = Args::parse(args, &["--root", "--fid", "--examples", "--release", "--out", "--timeout"], &["--json"], &[])?;
    let root = Path::new(a.required("--root")?);
    let binary = Path::new(a.required("--fid")?).canonicalize().map_err(|_| "BinaryMissing")?;
    let examples = Path::new(a.required("--examples")?);
    let out = Path::new(a.required("--out")?);
    let tag = a.required("--release")?;
    if !binary.is_file() || std::fs::File::open(&binary).is_err() {
        return Err("BinaryMissing".into());
    }
    if std::fs::read_dir(examples).is_err() {
        return Err("ExamplesUnreadable".into());
    }
    if !release(tag) {
        return Err("invalid release".into());
    }
    let timeout = a.get("--timeout").unwrap_or("600").parse::<u64>().map_err(|_| "invalid timeout")?;
    if timeout == 0 {
        return Err("invalid timeout".into());
    }
    let mut rows = vec![];
    let mut failed = false;
    let mut md = format!("# Journal replay for {tag}\n\n");
    let mut html=format!("<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Journal replay for {tag}</title><main><h1>Journal replay for {tag}</h1><ul>");
    for file in build::files(root)?.into_iter().filter(|s| s.ends_with(".md")) {
        let text = build::read(&root.join(&file))?;
        let manifest = parse(&text).ok();
        let play = || -> Result<Replay, String> {
            let m = manifest.as_ref().ok_or("manifest_invalid")?;
            let input = journal(root, &m.journal, &m.journal_sha256).map_err(|_| "manifest_invalid")?;
            let project = inside(examples, &m.example_project).filter(|p| p.is_dir()).ok_or("example_missing")?;
            replay(&binary, &project, &input, Duration::from_secs(timeout))
        };
        let r = play().unwrap_or_else(|reason| Replay::failed(&reason));
        failed |= !current(&r.outcome);
        let (kind, name, sha) = manifest.map(|m| (m.kind, m.journal, m.journal_sha256)).unwrap_or_default();
        let summary = build::escape(&format!("{file} — {} {}", r.outcome, r.reason)).replace(['\r', '\n'], " ");
        md.push_str(&format!("- {}\n", summary.replace(['[', ']', '*', '\u{60}'], " ")));
        html.push_str(&format!("<li>{summary}</li>"));
        rows.push(obj([
            ("file", V::Str(file)),
            ("kind", V::Str(kind)),
            ("journal", V::Str(name)),
            ("journal_sha256", V::Str(sha)),
            ("outcome", V::Str(r.outcome)),
            ("reason", V::Str(r.reason)),
            ("report_sha256", V::Str(r.sha)),
        ]));
    }
    html.push_str("</ul></main></html>\n");
    let data = canonical(&obj([("release", V::Str(tag.into())), ("items", V::Arr(rows))]))?;
    for (ext, bytes) in [("json", data.as_slice()), ("md", md.as_bytes()), ("html", html.as_bytes())] {
        atomic(&out.join(format!("repro-{tag}.{ext}")), bytes)?;
    }
    if a.flag("--json") {
        emit(&data)?
    } else {
        emit(md.as_bytes())?
    }
    Ok(u8::from(failed))
}
