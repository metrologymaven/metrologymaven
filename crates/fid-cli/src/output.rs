//! The single output sink (spec node AUTO.CLI.OUT, REQ-AUTO.CLI.OUT-001 and -004).
//!
//! An [`Output`] owns stdout until the final envelope is ready: logs, warnings and
//! progress can only reach stderr, and the one stdout write happens in
//! [`Output::finish`], which consumes the sink.

use crate::exit::ExitCode;
use fid_canon::{to_canonical_bytes, CValue};
use fid_surface::{valid_command_id, Envelope, ErrorCode};
use std::io::Write;

/// Command ID used for envelopes the CLI writes itself when no registered command applies
/// (usage errors before a command is resolved, internal errors with no valid command ID).
/// Not a registered command; the leaf's Open questions asks maintainers to settle it.
pub const CLI_COMMAND_ID: &str = "cli.invoke@1";

/// Output sink for one invocation.
pub struct Output<'a> {
    json: bool,
    stdout: &'a mut dyn Write,
    stderr: &'a mut dyn Write,
}

impl<'a> Output<'a> {
    /// A sink rendering JSON (`json == true`) or human-readable text.
    pub fn new(json: bool, stdout: &'a mut dyn Write, stderr: &'a mut dyn Write) -> Self {
        Output { json, stdout, stderr }
    }

    /// Whether `--json` is in effect.
    pub fn json(&self) -> bool {
        self.json
    }

    /// A log line (stderr).
    pub fn log(&mut self, msg: &str) {
        self.line("", msg);
    }

    /// A warning (stderr).
    pub fn warn(&mut self, msg: &str) {
        self.line("warning: ", msg);
    }

    /// A progress update (stderr).
    pub fn progress(&mut self, msg: &str) {
        self.line("progress: ", msg);
    }

    fn line(&mut self, prefix: &str, msg: &str) {
        // A failing stderr must not change the outcome; there is nowhere left to report it.
        let _ = writeln!(self.stderr, "{prefix}{}", sanitize(msg));
    }

    /// Writes the final envelope and returns the exit code (REQ-AUTO.CLI.OUT-001, -002, -004).
    ///
    /// With `--json`, stdout receives exactly one line of RFC 8785 JSON. If the envelope
    /// cannot be encoded, stdout stays empty, an `internal_error` envelope goes to stderr
    /// (preceded, without `--json`, by an `error[internal_error]:` line) and the exit code is 1.
    pub fn finish(self, env: &Envelope) -> ExitCode {
        // FLOW.DEADEND.CHECK has a diagnostic result even on failure.
        // Preserve both digests and every finding in the public envelope.
        let failure;
        let env = if env.command_id == "accept.check_fixes@1"
            && env.outcome == fid_surface::Outcome::Computed
            && matches!(&env.result, Some(fid_canon::CValue::Obj(fields))
                if matches!(fields.get("outcome"),Some(fid_canon::CValue::Str(status)) if status=="failed"))
        {
            let mut failed = Envelope::failed(
                &env.command_id,
                ErrorCode::ValidationError,
                "guided fix catalogue check failed",
                None,
            );
            failed.result = env.result.clone();
            failure = failed;
            &failure
        } else {
            env
        };
        let Output { json, stdout, stderr } = self;
        let bytes = match env.encode() {
            Ok(b) => b,
            Err(e) => return internal(json, stderr, &env.command_id, &format!("envelope could not be encoded: {e}")),
        };
        let text = if json {
            let mut b = bytes;
            b.push(b'\n');
            b
        } else {
            render_human(env).into_bytes()
        };
        match stdout.write_all(&text).and_then(|()| stdout.flush()) {
            Ok(()) => ExitCode::from_envelope(env),
            Err(e) => internal(json, stderr, &env.command_id, &format!("writing stdout: {e}")),
        }
    }
}

fn internal(json: bool, stderr: &mut dyn Write, command_id: &str, msg: &str) -> ExitCode {
    let id = if valid_command_id(command_id) { command_id } else { CLI_COMMAND_ID };
    let env = Envelope::failed(id, ErrorCode::InternalError, msg, None);
    // Human mode gets a readable line first; both modes get the envelope (Design, Errors).
    if !json {
        let _ = writeln!(stderr, "error[internal_error]: {}", sanitize(msg));
    }
    match env.encode() {
        Ok(mut b) => {
            b.push(b'\n');
            let _ = stderr.write_all(&b);
        }
        Err(_) if json => {
            let _ = writeln!(stderr, "error[internal_error]: {}", sanitize(msg));
        }
        Err(_) => {}
    }
    let _ = stderr.flush();
    ExitCode::Internal
}

/// Human-readable rendering of an envelope (REQ-AUTO.CLI.OUT-004). Deterministic (D0).
///
/// Lines: `<command_id>: <outcome>`, then `journal entry: <hash>` when committed,
/// `error[<code>]: <message>` when failed, `job:` / `request:` when present, one line for each
/// project that the result is about, and the result as canonical JSON. What a command made for a person
/// to read follows ([`printout`]), then what nobody must miss in the result ([`notices`]), on lines of their own. Control characters in text from the bus are
/// replaced.
///
/// A result that says `printout_only` is its lines and nothing else, for a file or another program.
pub fn render_human(env: &Envelope) -> String {
    if let (None, Some(CValue::Obj(o))) = (&env.error, &env.result) {
        if o.get("printout_only") == Some(&CValue::Bool(true)) {
            let mut lines = String::new();
            printout(&CValue::Obj(o.clone()), &mut lines);
            return lines;
        }
    }
    let mut s = format!("{}: {}\n", sanitize(&env.command_id), sanitize(env.outcome.as_str()));
    if let Some(h) = &env.journal_entry_hash {
        s.push_str(&format!("journal entry: {}\n", sanitize(h)));
    }
    if let Some(e) = &env.error {
        s.push_str(&format!("error[{}]: {}\n", sanitize(e.code.as_str()), sanitize(&e.message)));
    }
    if let Some(j) = &env.job_id {
        s.push_str(&format!("job: {}\n", sanitize(j)));
    }
    if let Some(r) = &env.request_id {
        s.push_str(&format!("request: {}\n", sanitize(r)));
    }
    if let Some(r) = &env.result {
        for line in project_lines(r) {
            s.push_str(&format!("{}\n", sanitize(&line)));
        }
        if let Ok(b) = to_canonical_bytes(r) {
            s.push_str(&format!("result: {}\n", sanitize(&String::from_utf8_lossy(&b))));
        }
        printout(r, &mut s);
        notices(r, &mut s);
    }
    s
}

/// The lines that a command made for a person to read, such as a table (`UNC.UEC.BUDGET`): the member
/// `printout`, if it is a list of texts.
fn printout(result: &CValue, s: &mut String) {
    let CValue::Obj(o) = result else { return };
    let Some(CValue::Arr(lines)) = o.get("printout") else { return };
    let text = |v: &CValue| if let CValue::Str(t) = v { Some(sanitize(t)) } else { None };
    for line in lines.iter().map_while(text) {
        s.push_str(&line);
        s.push('\n');
    }
}

/// The ID, folder and name of the project in a result, or of each one in its list of `projects`. The ID is
/// first, because the name is any text.
fn project_lines(result: &CValue) -> Vec<String> {
    let line = |v: &CValue| {
        let CValue::Obj(o) = v else { return None };
        let field = |k: &str| if let Some(CValue::Str(s)) = o.get(k) { Some(s.as_str()) } else { None };
        Some(format!("project {} in {}: {}", field("project")?, field("handle")?, field("label")?))
    };
    match result {
        CValue::Obj(o) => match o.get("projects") {
            Some(CValue::Arr(rows)) => rows.iter().filter_map(line).collect(),
            _ => line(result).into_iter().collect(),
        },
        _ => Vec::new(),
    }
}

/// The most `warning:` lines; the result has them all.
const MAX_WARNINGS: usize = 20;

/// The parts of a result that say something is wrong although the command itself went well:
/// `outcome: <word>` where a result has one, `reason: <text>` and `advice: <text>` for a run that did not succeed, and
/// `warning: <text>` for each of its `warnings`, `doubt: <text>` for each of its
/// `doubts` and `advice: <text>` for each entry of a list `advice`.
fn notices(result: &CValue, s: &mut String) {
    let CValue::Obj(o) = result else { return };
    let text = |v: Option<&CValue>| match v {
        Some(CValue::Str(t)) => Some(sanitize(t)),
        _ => None,
    };
    let outcome = text(o.get("outcome"));
    let error = o.get("error").filter(|e| matches!(e, CValue::Obj(_)));
    if let Some(outcome) = outcome {
        s.push_str(&format!("outcome: {outcome}\n"));
    }
    if let Some(CValue::Obj(e)) = error {
        for (label, key) in [("reason", "text"), ("advice", "advice")] {
            if let Some(t) = text(e.get(key)) {
                s.push_str(&format!("{label}: {t}\n"));
            }
        }
    }
    // How something stands that a read shows, such as an old run, with the reason if it did not go well.
    if let (Some(state), Some(why)) = (text(o.get("state")), text(o.get("why"))) {
        s.push_str(&format!("state: {state}\nreason: {why}\n"));
        if let Some(advice) = text(o.get("advice")) {
            s.push_str(&format!("advice: {advice}\n"));
        }
    }
    for (label, key) in [("warning", "warnings"), ("doubt", "doubts"), ("advice", "advice")] {
        let Some(CValue::Arr(all)) = o.get(key) else { continue };
        // A printout that has it already says it once.
        let printed = |t: &str| match o.get("printout") {
            Some(CValue::Arr(lines)) => {
                lines.iter().any(|l| matches!(l, CValue::Str(l) if sanitize(l).ends_with(t) && !t.is_empty()))
            }
            _ => false,
        };
        for w in all.iter().take(MAX_WARNINGS) {
            let said = match w {
                CValue::Obj(w) => {
                    let detail = match w.get("detail") {
                        Some(CValue::Obj(d)) => text(d.get("text")),
                        d => text(d),
                    };
                    let coded = |d: String| text(w.get("code")).map_or(d.clone(), |c| format!("{c}: {d}"));
                    text(w.get("message")).or_else(|| detail.map(coded)).or_else(|| text(w.get("code")))
                }
                w => text(Some(w)),
            };
            let raw = || to_canonical_bytes(w).map(|b| sanitize(&String::from_utf8_lossy(&b))).unwrap_or_default();
            let said = said.unwrap_or_else(raw);
            if !printed(&said) {
                s.push_str(&format!("{label}: {said}\n"));
            }
        }
        if let Some(more @ 1..) = all.len().checked_sub(MAX_WARNINGS) {
            s.push_str(&format!("{label}: and {more} more, in the result\n"));
        }
    }
}

/// Replaces control characters (including newlines and escape sequences) and the characters that turn the
/// direction of the text or break a line, so untrusted text cannot forge extra lines, drive the terminal
/// or show in another order than it has.
fn sanitize(s: &str) -> String {
    let turns =
        |c| matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    s.chars().map(|c| if c.is_control() || turns(c) { '\u{fffd}' } else { c }).collect()
}
