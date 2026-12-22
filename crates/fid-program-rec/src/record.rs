//! Recording: start, pause, resume and stop (spec node `AUTO.REC.MACRO`).
//!
//! A recording stores nothing but marks. `program.record_start@1`, `program.record_pause@1` and
//! `program.record_resume@1` are entries among the recorded ones, and `program.record_stop@1`
//! makes the draft from what lies between them, exactly as `program.from_journal@1` does from a
//! range. So a recording outlives the process, and undoing back over its start mark ends it.
//!
//! At most one recording is active on a branch. Whether one is, and whether it is paused, is part
//! of [`ProgramState`]; [`Recording::step`] is the one rule, for the command and for the fold.

use crate::bus::{convert_error, detail, Call, Draft, Reply};
use crate::conv::{convert_if, RecordedCommand};
use fid_bus::error::{BusError, InternalReason, PreconditionReason};
use fid_canon::CValue;
use fid_types::Digest;
use std::collections::BTreeMap;

/// `program.record_start@1`.
pub const RECORD_START: &str = "program.record_start@1";
/// `program.record_pause@1`.
pub const RECORD_PAUSE: &str = "program.record_pause@1";
/// `program.record_resume@1`.
pub const RECORD_RESUME: &str = "program.record_resume@1";
/// `program.record_stop@1`, whose event is the draft it makes.
pub const RECORD_STOP: &str = "program.record_stop@1";
/// The events that are marks only.
pub const MARKS: [&str; 3] = [RECORD_PAUSE, RECORD_RESUME, RECORD_START];

/// The active recording of a branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recording {
    /// The entry of its start mark.
    pub start: Digest,
    pub title: Option<String>,
    pub paused: bool,
}

/// Why a mark cannot be set now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkError {
    AlreadyRecording,
    NotRecording,
    /// Pausing a paused recording, or resuming one that is not.
    NoChange,
}

impl std::fmt::Display for MarkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            MarkError::AlreadyRecording => "already_recording: stop the recording of this branch first",
            MarkError::NotRecording => "not_recording: this branch has no active recording",
            MarkError::NoChange => "not_recording: the recording is in that state already",
        })
    }
}

impl Recording {
    /// The recording after `command` in the entry `entry`, whose title is `title`.
    pub fn step(
        now: Option<&Recording>,
        command: &str,
        entry: Digest,
        title: Option<String>,
    ) -> Result<Option<Recording>, MarkError> {
        match (command, now) {
            (RECORD_START, None) => Ok(Some(Recording { start: entry, title, paused: false })),
            (RECORD_START, Some(_)) => Err(MarkError::AlreadyRecording),
            (_, None) => Err(MarkError::NotRecording),
            (RECORD_STOP, Some(_)) => Ok(None),
            (_, Some(r)) => {
                let paused = command == RECORD_PAUSE;
                if r.paused == paused {
                    return Err(MarkError::NoChange);
                }
                Ok(Some(Recording { paused, ..r.clone() }))
            }
        }
    }
}

/// For every command of `path`, whether it belongs to the recording that started with the entry
/// `start`: it comes after the mark and not in a paused span.
pub fn recorded(path: &[RecordedCommand], start: &Digest) -> Vec<bool> {
    let (mut on, mut paused) = (false, false);
    let one = |c: &RecordedCommand| {
        if c.entry == *start {
            on = true;
            return false;
        }
        match format!("{}@{}", c.command, c.major).as_str() {
            RECORD_PAUSE => paused = true,
            RECORD_RESUME => paused = false,
            _ => return on && !paused,
        }
        false
    };
    path.iter().map(one).collect()
}

const STATE: &str = r#""recording":{"enum":["active","paused"]}"#;

/// The definitions' texts.
pub(crate) fn rows() -> [Draft; 4] {
    let mark = |id, title, description, params| Draft {
        id,
        title,
        description,
        params,
        required: "",
        result: STATE,
        fs_effect: "none",
        web_note: "",
        writes: true,
    };
    [
        mark(
            "program.record_start",
            "Start recording",
            "Starts to record a program: every command that changes the project from here on becomes a step when the recording is stopped.",
            r#""title":{"type":"string","minLength":1,"maxLength":256}"#,
        ),
        mark(
            "program.record_pause",
            "Pause recording",
            "Pauses the recording: commands from here on are no steps of the program.",
            "",
        ),
        mark("program.record_resume", "Resume recording", "Goes on with a paused recording.", ""),
        Draft {
            result: r#"COUNTS,"skipped":{"type":"array","items":{"type":"object"}}"#,
            ..mark(
                "program.record_stop",
                "Stop recording",
                "Stops the recording and makes a draft program of it: one step per recorded command that changed the project, with the arguments as entered.",
                crate::bus::SHARED,
            )
        },
    ]
}

/// The handler of the command `id`, if it is one of this module.
pub(crate) fn handler(id: &str) -> Option<fn(&Call<'_>) -> Reply> {
    match id {
        "program.record_stop" => Some(run_stop),
        id if id.starts_with("program.record_") => Some(run_mark),
        _ => None,
    }
}

fn refuse(e: MarkError) -> BusError {
    BusError::Precondition(PreconditionReason::InvalidTransition, detail(&e))
}

fn run_mark(c: &Call<'_>) -> Reply {
    let state = c.state()?;
    let command = format!("{}@{}", c.def.id, c.def.major);
    // The entry is not written yet; its hash plays no part in the answer.
    let next = Recording::step(state.recording(), &command, Digest::from_bytes([0; 32]), None).map_err(refuse)?;
    let title = c.text("title").map_or(CValue::Null, |t| CValue::Str(t.to_owned()));
    let is = if next.is_some_and(|r| r.paused) { "paused" } else { "active" };
    let result = CValue::Obj(BTreeMap::from([("recording".to_owned(), CValue::Str(is.to_owned()))]));
    Ok((vec![c.event(crate::draft::obj([("title", title)]))?], Some(result)))
}

fn run_stop(c: &Call<'_>) -> Reply {
    let state = c.state()?;
    let recording = state.recording().ok_or_else(|| refuse(MarkError::NotRecording))?;
    let path = c.host.history(c.host.branch())?;
    let within = recorded(&path, &recording.start);
    let picked = |i: usize, _: &RecordedCommand| within.get(i) == Some(&true);
    let id = c.host.new_id()?;
    let made = convert_if(
        &path,
        &picked,
        recording.title.as_deref(),
        &c.shared()?,
        &c.host.default_stage()?,
        id,
        &c.manifest()?,
    );
    c.converted(made.map_err(|e| convert_error(&e))?)
}

/// What the fold needs of a mark: its title. `Err` for another body.
pub(crate) fn title_of(body: &CValue) -> Result<Option<String>, &'static str> {
    match body {
        CValue::Obj(o) if o.len() == 1 => match o.get("title") {
            Some(CValue::Null) => Ok(None),
            Some(CValue::Str(t)) => Ok(Some(t.clone())),
            _ => Err("a mark's title is mistyped"),
        },
        _ => Err("a mark has exactly a title"),
    }
}

/// The error of a fold that meets a mark which does not follow.
pub(crate) fn damaged(e: MarkError) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, detail(&e))
}
