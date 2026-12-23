//! Cuts of a file that `tools/video-encode` made from a journaled frame sequence
//! (OUTR.CONTENT.VIDEO.REC-006 to 010, D-073). The record only says what to compare. Whether the
//! pictures are the frames is found out by the program that `--compare` names or, where the frames are not
//! at hand, from the small pictures of them in the package.
use crate::site::import::{hash_file, read_bounded};
use crate::video_edl::JOURNAL_LIMIT;
use crate::video_package::{file, io_error, read, string, Finding, Object, TEXT_LIMIT};
use fid_canon::CValue;
use fid_capture_video::file::{
    pictures,
    reduced::{compare, Fault, Grid, LIMIT},
    stream,
};
use fid_types::{CommandId, Digest};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

pub(crate) const RECORD: &str = "encoding.json";
const MANIFEST: &str = "viewtrack/animation.json";
const MEDIA: &str = "media.webm";
const REFERENCE: &str = "reference.png";
/// Largest video and reference that are read into memory.
const MEDIA_LIMIT: u64 = 64 * 1024 * 1024;
/// Two seconds that say the same frame may differ by the rounding of the edit list, in nanoseconds.
const SAME_NS: u64 = 1000;

/// What `--frames`, `--compare`, `--decoder` and `--timeout` give.
pub(crate) struct Compare {
    pub frames: Option<PathBuf>,
    pub program: Option<PathBuf>,
    /// `dav1d`, for the reduced comparison where the frames are not at hand.
    pub decoder: Option<PathBuf>,
    pub timeout: Duration,
}

pub(crate) struct Encoding {
    pub media: Digest,
    manifest: Digest,
    reference: Digest,
    fps: u64,
}

/// A comparison that every picture passed: whether of whole pictures, and the digest of the program that it
/// needed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Compared {
    pub full: bool,
    pub program: Digest,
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
        if string(record, "format")? != "video-encoding@3" {
            return None;
        }
        let (input, output) = (object(record.get("input"))?, object(record.get("output"))?);
        Some(Encoding {
            media: Digest::parse(string(output, "sha256")?).ok()?,
            manifest: Digest::parse(string(input, "manifest")?).ok()?,
            reference: Digest::parse(string(object(record.get("reference"))?, "sha256")?).ok()?,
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

/// Width, height and number of the frames.
fn frames(text: &str) -> Option<[u64; 3]> {
    let value = fid_canon::parse_with_limits(text.as_bytes(), JOURNAL_LIMIT as usize, 64).ok()?;
    let manifest = object(Some(&value))?;
    let get = |key, max| whole(manifest.get(key), max);
    Some([get("width", 8192.0)?, get("height", 8192.0)?, get("frame_count", 3600.0)?])
}

/// Checks one cut of the encoded file. Returns the comparison of its pictures.
pub(crate) fn check(
    root: &Path,
    encoding: &Encoding,
    cut: &Cut,
    journal: Option<&str>,
    how: &Compare,
    findings: &mut Vec<Finding>,
) -> Result<Option<Compared>, String> {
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
    if !file(&root.join(REFERENCE))? {
        found("reference_missing");
    } else if hash_file(&root.join(REFERENCE)).map_err(io_error)? != encoding.reference {
        found("reference_digest_mismatch");
    }
    let manifest = root.join(MANIFEST);
    let mut shown = None;
    if !file(&manifest)? {
        found("sequence_missing");
    } else if hash_file(&manifest).map_err(io_error)? != encoding.manifest {
        found("sequence_digest_mismatch");
    } else {
        // The length is that of the frames, whatever the record or the file says.
        shown = frames(&read(&manifest, JOURNAL_LIMIT)?);
        let end = shown.map(|[_, _, n]| n * 1_000_000_000 / encoding.fps);
        let covers = cut.start_ns == 0 && end.is_some_and(|end| end.abs_diff(cut.end_ns) <= SAME_NS);
        if !cut.alone || !covers {
            found("encoding_not_whole");
        }
    }
    if findings.len() > before {
        return Ok(None);
    }
    let full = how.frames.as_ref().zip(how.program.as_ref());
    let (result, program) = match (full, &how.decoder, shown) {
        (Some((frames, program)), _, _) => {
            let run = Run { program, manifest: &manifest, frames, media: &media, record: &root.join(RECORD) };
            let result = match run.status(how.timeout) {
                Some(0) => Ok(()),
                Some(1) => Err("picture_mismatch"),
                _ => Err("comparison_not_run"),
            };
            (result, program)
        }
        // Without the frames: their small pictures, which were made when the video was.
        (None, Some(decoder), Some(shown)) => (reduced(root, shown, encoding.fps, decoder, how.timeout), decoder),
        _ => {
            findings.push(Finding::new("edit.toml", "comparison_not_run").at("operation", cut.index));
            return Ok(None);
        }
    };
    let code = match (result, hash_file(program)) {
        (Ok(()), Ok(program)) => return Ok(Some(Compared { full: full.is_some(), program })),
        (Err(code), _) => code,
        (Ok(()), Err(_)) => "comparison_not_run",
    };
    findings.push(Finding::new("edit.toml", code).at("operation", cut.index));
    Ok(None)
}

/// Decodes the file and compares every picture with the small one of its frame.
fn reduced(
    root: &Path,
    [width, height, count]: [u64; 3],
    fps: u64,
    decoder: &Path,
    timeout: Duration,
) -> Result<(), &'static str> {
    const NOT_RUN: &str = "comparison_not_run";
    let say = |why: &str| eprintln!("reduced comparison: {why}");
    let count = count as usize;
    let grid = Grid::new(width as usize, height as usize).ok_or(NOT_RUN)?;
    let small = small_pictures(&root.join(REFERENCE), &grid, count).ok_or("reference_mismatch")?;
    let media = read_bounded(&root.join(MEDIA), MEDIA_LIMIT).map_err(|_| NOT_RUN)?;
    let blocks = pictures(&media, [width as u32, height as u32], fps as u32, count).map_err(|why| {
        say(&why);
        "picture_mismatch"
    })?;
    let folder = tempfile::tempdir().map_err(|_| NOT_RUN)?;
    let (input, complaints) = (folder.path().join("video.obu"), folder.path().join("complaints"));
    std::fs::write(&input, stream(&blocks)).map_err(|_| NOT_RUN)?;
    let mut command = quiet(decoder).ok_or(NOT_RUN)?;
    command.args(["-q", "--muxer", "yuv", "-i"]).arg(&input).args(["-o", "-"]).stdout(Stdio::piped());
    command.stderr(std::fs::File::create(&complaints).map_err(|_| NOT_RUN)?);
    let mut child = command.spawn().map_err(|_| NOT_RUN)?;
    let mut pipe = child.stdout.take().ok_or(NOT_RUN)?;
    // Read in a thread of its own: whatever holds the pipe open, this ends when the time is over.
    let start = Instant::now();
    let (done, wait) = channel();
    std::thread::spawn(move || {
        let result = compare(&mut pipe, &grid, &small, count);
        drop(pipe);
        let _ = done.send(result);
    });
    let result = wait.recv_timeout(timeout).ok();
    let status = ended(&mut child, start, if result.is_some() { timeout } else { Duration::ZERO });
    let (Some(result), Some(status)) = (result, status) else {
        say("the decoder did not end in time");
        return Err(NOT_RUN);
    };
    let complaints = std::fs::read(&complaints).map_err(|_| NOT_RUN)?;
    match result {
        // A picture was there and is another one, whatever became of the decoder.
        Err(Fault::Differs(why)) => {
            say(&why);
            Err("picture_mismatch")
        }
        Err(Fault::Reference(_)) => Err("reference_mismatch"),
        // A decoder that failed has shown nothing about the file, whatever it wrote before.
        _ if !status.success() => Err(NOT_RUN),
        // It ends well even when it could not decode a picture that is not shown. A player stops there.
        _ if !complaints.is_empty() => {
            say(&format!("the decoder says: {}", String::from_utf8_lossy(&complaints).trim()));
            Err("picture_mismatch")
        }
        Err(Fault::Short(why)) => {
            say(&why);
            Err("picture_mismatch")
        }
        Ok(worst) => {
            say(&format!("no cell is off by more than {worst:.2} (at most {LIMIT})"));
            Ok(())
        }
    }
}

/// Waits for a program until `timeout` after `start`, then stops it. `None` when it had to be stopped.
fn ended(child: &mut Child, start: Instant, timeout: Duration) -> Option<ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// The small pictures of all frames, or `None` when the file is not a picture of that size.
fn small_pictures(path: &Path, grid: &Grid, count: usize) -> Option<Vec<u8>> {
    let bytes = read_bounded(path, MEDIA_LIMIT).ok()?;
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().ok()?;
    let [columns, rows] = grid.small();
    let info = reader.info();
    let form = (info.width as usize, info.height as usize, info.color_type, info.bit_depth);
    if form != (columns, rows.checked_mul(count)?, png::ColorType::Rgb, png::BitDepth::Eight) {
        return None;
    }
    let mut out = vec![0; reader.output_buffer_size()?];
    reader.next_frame(&mut out).ok()?;
    Some(out)
}

/// A program by its full path, with no input and only what it needs from the environment.
fn quiet(program: &Path) -> Option<Command> {
    // A bare name would be looked up in the search path, and another file would have been hashed.
    let mut command = Command::new(program.canonicalize().ok()?);
    command.env_clear().stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::inherit());
    // SystemRoot: without it no Windows program can start.
    for key in ["PATH", "HOME", "TMPDIR", "TEMP", "TMP", "SystemRoot"] {
        if let Some(v) = std::env::var_os(key) {
            command.env(key, v);
        }
    }
    Some(command)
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
        let mut command = quiet(self.program)?;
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
        ended(&mut command.spawn().ok()?, Instant::now(), timeout)?.code()
    }
}
