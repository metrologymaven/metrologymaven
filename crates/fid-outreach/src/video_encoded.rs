//! Cuts of a file that `tools/video-encode` made from a journaled frame sequence
//! (OUTR.CONTENT.VIDEO.REC-006 to 009, D-073). The record only says what to compare. Whether the
//! pictures are the frames is found out by the program that `--compare` names.
use crate::site::import::hash_file;
use crate::video_edl::JOURNAL_LIMIT;
use crate::video_package::{file, io_error, read, string, Finding, Object, TEXT_LIMIT};
use fid_canon::CValue;
use fid_types::{CommandId, Digest};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) const RECORD: &str = "encoding.json";
const MANIFEST: &str = "viewtrack/animation.json";
const MEDIA: &str = "media.webm";
/// Two seconds that say the same frame may differ by the rounding of the edit list, in nanoseconds.
const SAME_NS: u64 = 1000;

/// What `--frames`, `--compare` and `--timeout` give.
pub(crate) struct Compare {
    pub frames: Option<PathBuf>,
    pub program: Option<PathBuf>,
    pub timeout: Duration,
}

pub(crate) struct Encoding {
    pub media: Digest,
    manifest: Digest,
    fps: u64,
}

/// One cut, as the edit list has it.
pub(crate) struct Cut {
    pub index: usize,
    pub start_ns: u64,
    pub end_ns: u64,
    /// Whether the edit list has nothing else.
    pub alone: bool,
}

fn object(v: Option<&CValue>) -> Option<&Object> {
    match v {
        Some(CValue::Obj(o)) => Some(o),
        _ => None,
    }
}
fn whole(v: Option<&CValue>, max: f64) -> Option<u64> {
    match v {
        Some(CValue::Num(n)) if n.fract() == 0.0 && (1.0..=max).contains(n) => Some(*n as u64),
        _ => None,
    }
}

/// The encoding record of the package. One that is not there or is not such a record names nothing.
pub(crate) fn record(root: &Path) -> Result<Option<Encoding>, String> {
    let path = root.join(RECORD);
    if !file(&path)? {
        return Ok(None);
    }
    let parse = |text: &str| -> Option<Encoding> {
        let value = fid_canon::parse_with_limits(text.as_bytes(), TEXT_LIMIT as usize, 16).ok()?;
        let record = object(Some(&value))?;
        if string(record, "format")? != "video-encoding@2" {
            return None;
        }
        let (input, output) = (object(record.get("input"))?, object(record.get("output"))?);
        Some(Encoding {
            media: Digest::parse(string(output, "sha256")?).ok()?,
            manifest: Digest::parse(string(input, "manifest")?).ok()?,
            fps: whole(input.get("fps"), 60.0)?,
        })
    };
    Ok(parse(&read(&path, TEXT_LIMIT)?))
}

/// The frame manifest that a journal line says the software made: the events of a full entry, or the
/// result fields of a projection.
fn sequence(row: &Object, wanted: &str) -> bool {
    let named = |o: &Object| string(o, "manifest_digest") == Some(wanted);
    if let Some(header) = object(row.get("header")) {
        let Some(command) = object(header.get("command")) else { return false };
        if string(header, "kind") != Some("command") || string(command, "id") != Some("capture.render_animation") {
            return false;
        }
        let Some(CValue::Arr(events)) = object(row.get("payload")).and_then(|p| p.get("events")) else {
            return false;
        };
        return events.iter().any(|e| object(Some(e)).and_then(|e| object(e.get("body"))).is_some_and(named));
    }
    string(row, "command")
        .and_then(|c| CommandId::parse(c).ok())
        .is_some_and(|c| c.name() == "capture.render_animation" && c.major() > 0)
        && named(row)
}

fn journaled(journal: &str, wanted: Digest) -> Result<bool, String> {
    let wanted = wanted.to_string();
    for (i, line) in journal.lines().enumerate() {
        let Ok(CValue::Obj(row)) = fid_canon::parse_with_limits(line.as_bytes(), TEXT_LIMIT as usize, 64) else {
            return Err(format!("InputUnreadable: journal line {}", i + 1));
        };
        if sequence(&row, &wanted) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn frame_count(text: &str) -> Option<u64> {
    let value = fid_canon::parse_with_limits(text.as_bytes(), JOURNAL_LIMIT as usize, 64).ok()?;
    whole(object(Some(&value))?.get("frame_count"), 3600.0)
}

/// Checks one cut of the encoded file. Returns the digest of the program that compared the pictures.
pub(crate) fn check(
    root: &Path,
    encoding: &Encoding,
    cut: &Cut,
    journal: Option<&str>,
    how: &Compare,
    findings: &mut Vec<Finding>,
) -> Result<Option<Digest>, String> {
    let before = findings.len();
    let mut found = |code| findings.push(Finding::new("edit.toml", code).at("operation", cut.index));
    let media = root.join(MEDIA);
    if !file(&media)? {
        found("segment_missing");
    } else if hash_file(&media).map_err(io_error)? != encoding.media {
        found("media_not_compared");
    }
    if !journal.map(|j| journaled(j, encoding.manifest)).transpose()?.unwrap_or(false) {
        found("sequence_not_journaled");
    }
    let manifest = root.join(MANIFEST);
    if !file(&manifest)? {
        found("sequence_missing");
    } else if hash_file(&manifest).map_err(io_error)? != encoding.manifest {
        found("sequence_digest_mismatch");
    } else {
        // The length is that of the frames, whatever the record or the file says.
        let end = frame_count(&read(&manifest, JOURNAL_LIMIT)?).map(|n| n * 1_000_000_000 / encoding.fps);
        let covers = cut.start_ns == 0 && end.is_some_and(|end| end.abs_diff(cut.end_ns) <= SAME_NS);
        if !cut.alone || !covers {
            found("encoding_not_whole");
        }
    }
    if findings.len() > before {
        return Ok(None);
    }
    let (Some(frames), Some(program)) = (&how.frames, &how.program) else {
        findings.push(Finding::new("edit.toml", "comparison_not_run").at("operation", cut.index));
        return Ok(None);
    };
    let run = Run { program, manifest: &manifest, frames, media: &media, record: &root.join(RECORD) };
    let digest = hash_file(program).ok();
    let (code, digest) = match run.status(how.timeout).filter(|_| digest.is_some()) {
        Some(0) => return Ok(digest),
        Some(1) => ("picture_mismatch", digest),
        _ => ("comparison_not_run", None),
    };
    findings.push(Finding::new("edit.toml", code).at("operation", cut.index));
    Ok(digest)
}

struct Run<'a> {
    program: &'a Path,
    manifest: &'a Path,
    frames: &'a Path,
    media: &'a Path,
    record: &'a Path,
}
impl Run<'_> {
    /// The exit status. `None` when the program did not start or did not end by itself in time.
    fn status(&self, timeout: Duration) -> Option<i32> {
        // A bare name would be looked up in the search path, and another file would have been hashed.
        let program = self.program.canonicalize().ok()?;
        let mut command = Command::new(program);
        command.arg("verify");
        let files = [
            ("--manifest", self.manifest),
            ("--frames", self.frames),
            ("--media", self.media),
            ("--record", self.record),
        ];
        for (key, path) in files {
            command.arg(key).arg(path);
        }
        command.env_clear().stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::inherit());
        // SystemRoot: without it no Windows program can start.
        for key in ["PATH", "HOME", "TMPDIR", "TEMP", "TMP", "SystemRoot"] {
            if let Some(v) = std::env::var_os(key) {
                command.env(key, v);
            }
        }
        let start = Instant::now();
        let mut child = command.spawn().ok()?;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.code(),
                Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }
}
