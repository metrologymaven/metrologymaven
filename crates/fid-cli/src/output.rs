//! The single output sink (spec node AUTO.CLI.OUT, REQ-AUTO.CLI.OUT-001 and -004).
//!
//! An [`Output`] owns stdout until the final envelope is ready: logs, warnings and
//! progress can only reach stderr, and the one stdout write happens in
//! [`Output::finish`], which consumes the sink.

use crate::exit::ExitCode;
use crate::show::People;
use crate::units::{readable, Units};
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
    /// How the readable text shows lengths and angles; `None` is SI.
    units: Option<Units>,
    /// The result schema of the command, or that of the events of a dry run.
    schema: Option<CValue>,
    /// How a person at a terminal sees the answer; `None` is the text for a pipe.
    people: Option<People>,
}

impl<'a> Output<'a> {
    /// A sink rendering JSON (`json == true`) or human-readable text.
    pub fn new(json: bool, stdout: &'a mut dyn Write, stderr: &'a mut dyn Write) -> Self {
        Output { json, stdout, stderr, units: None, schema: None, people: None }
    }

    /// Shows the lengths and angles of the readable text in `units` (REQ-AUTO.CLI.OUT-005), by the
    /// result schema of the command. JSON stays SI.
    pub fn in_units(mut self, units: Units, schema: Option<&CValue>) -> Self {
        self.units = Some(units);
        self.schema = schema.cloned();
        self
    }

    /// Shows them in SI with every digit. A person at a terminal sees the unit beside each.
    pub fn in_si(mut self, schema: Option<&CValue>) -> Self {
        self.schema = schema.cloned();
        self
    }

    /// Shows the answer for a person at a terminal (REQ-AUTO.CLI.OUT-008). JSON is not changed.
    pub fn for_people(mut self, people: Option<People>) -> Self {
        self.people = people;
        self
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
        let Output { json, stdout, stderr, units, schema, people } = self;
        let bytes = match env.encode() {
            Ok(b) => b,
            Err(e) => return internal(json, stderr, &env.command_id, &format!("envelope could not be encoded: {e}")),
        };
        let text = if json {
            let mut b = bytes;
            b.push(b'\n');
            b
        } else {
            let scaled = env.result.as_ref().map(|result| match env.outcome {
                fid_surface::Outcome::DryRun => crate::units::scales(result),
                _ => result.clone(),
            });
            let result = match (&units, &env.result, &scaled) {
                (_, _, Some(scaled)) if people.is_some() => {
                    Some(crate::units::for_people(scaled, schema.as_ref(), units))
                }
                (Some(units), _, Some(scaled)) => Some(readable(scaled, schema.as_ref(), *units)),
                (_, result, _) => result.clone(),
            };
            match &people {
                Some(people) => crate::show::answer(env, result.as_ref(), people).into_bytes(),
                None => render_human(&Envelope { result, ..env.clone() }).into_bytes(),
            }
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
/// `error[<code>]: <message>` when failed, `job:` / `request:` when present, the summary of a replay, one line for each
/// project that the result is about, and the result as canonical JSON. What a command made for a person
/// to read follows ([`printout`]), then what nobody must miss in the result ([`notices`]), on lines of their own. Control characters in text from the bus are
/// replaced.
///
/// A result that says `printout_only` is its lines and nothing else, for a file or another program.
pub fn render_human(env: &Envelope) -> String {
    if let (None, Some(CValue::Obj(o))) = (&env.error, &env.result) {
        if let Some(lines) = printed_only(o) {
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
        if let Some(CValue::Str(summary)) = replay_summary(r) {
            s.push_str(&format!("summary: {}\n", sanitize(summary)));
        }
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
pub(crate) fn printout(result: &CValue, s: &mut String) {
    let CValue::Obj(o) = result else { return };
    let Some(CValue::Arr(lines)) = o.get("printout") else { return };
    let text = |v: &CValue| if let CValue::Str(t) = v { Some(sanitize(t)) } else { None };
    for line in lines.iter().map_while(text) {
        s.push_str(&line);
        s.push('\n');
    }
}

/// The printout of a result that is nothing else.
pub(crate) fn printed_only(result: &std::collections::BTreeMap<String, CValue>) -> Option<String> {
    let only = result.get("printout_only") == Some(&CValue::Bool(true));
    only.then(|| {
        let mut lines = String::new();
        printout(&CValue::Obj(result.clone()), &mut lines);
        lines
    })
}

/// What a replay report says of its outcome in words. It stands before the report, which is long.
fn replay_summary(result: &CValue) -> Option<&CValue> {
    let CValue::Obj(o) = result else { return None };
    o.get("summary").filter(|_| o.contains_key("aggregate"))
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
/// `warning: <text>` for each of its `warnings`, for an answer that may not be the best one and for points
/// that were left out ([`quiet`]), `doubt: <text>` for each of its `doubts` and `advice: <text>` for each entry of
/// a list `advice`. None of these lines stands twice.
/// A decision on a part has its reason and each sentence about what is not proven, what it rests on and what else to
/// know on a line of its own.
pub(crate) fn notices(result: &CValue, s: &mut String) {
    let CValue::Obj(o) = result else { return };
    let text = |v: Option<&CValue>| match v {
        Some(CValue::Str(t)) => Some(sanitize(t)),
        _ => None,
    };
    let outcome = text(o.get("outcome"));
    let error = o.get("error").filter(|e| matches!(e, CValue::Obj(_)));
    if let Some(outcome) = outcome {
        // A decision on a part stands with what has to be true for it.
        let holds = text(o.get("holds_if")).map_or_else(String::new, |t| format!(", if {t}"));
        s.push_str(&format!("outcome: {outcome}{holds}\n"));
    }
    if let Some(CValue::Obj(e)) = error {
        for (label, key) in [("reason", "text"), ("advice", "advice")] {
            if let Some(t) = text(e.get(key)) {
                s.push_str(&format!("{label}: {t}\n"));
            }
        }
    }
    if let Some(CValue::Arr(rests)) = o.get("judged_on") {
        let mut line = |label: &str, t: Option<String>| {
            if let Some(t) = t {
                s.push_str(&format!("{label}: {t}\n"));
            }
        };
        line("reason", text(o.get("reason")));
        let list = |k: &str| if let Some(CValue::Arr(a)) = o.get(k) { a.as_slice() } else { &[] };
        for gap in list("not_proven") {
            let CValue::Obj(gap) = gap else { continue };
            line("not proven", text(gap.get("text")));
            line("next", text(gap.get("next")));
        }
        line("advice", text(o.get("advice")));
        for sentence in rests {
            line("judged on", text(Some(sentence)));
        }
        for sentence in list("notice") {
            line("note", text(Some(sentence)));
        }
        line("note", text(o.get("notice")));
    }
    let mut found = Vec::new();
    quiet(result, 0, &mut found);
    for said in &found {
        s.push_str(&format!("warning: {}\n", sanitize(said)));
    }
    if let Some(CValue::Arr(notes)) = o.get("notes") {
        for note in notes.iter().filter_map(|n| text(Some(n))) {
            s.push_str(&format!("note: {note}\n"));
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
            Some(CValue::Arr(lines)) => lines.iter().any(
                |l| matches!(l, CValue::Str(l) if { let l = sanitize(l); l == t || l.ends_with(&format!(": {t}")) }),
            ),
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
            let line = format!("{label}: {said}");
            if !printed(&said) && !s.lines().any(|before| before == line) {
                s.push_str(&line);
                s.push('\n');
            }
        }
        if let Some(more @ 1..) = all.len().checked_sub(MAX_WARNINGS) {
            s.push_str(&format!("{label}: and {more} more, in the result\n"));
        }
    }
}

/// Point numbers in a line about points that were left out.
const MAX_POINTS: usize = 10;

/// What a member somewhere in a result says and a reader would miss: `optimum` of a search that does not
/// rule out a better answer, and the points that a `rejection` left out. It goes by the members and not by
/// the command, so a stored value and a step of a program say it too.
fn quiet(v: &CValue, depth: usize, out: &mut Vec<String>) {
    let CValue::Obj(o) = v else {
        if let CValue::Arr(all) = v {
            all.iter().filter(|_| depth < 16).for_each(|v| quiet(v, depth + 1, out));
        }
        return;
    };
    let mut say = |line: String| {
        if out.len() < MAX_WARNINGS && !out.contains(&line) {
            out.push(line);
        }
    };
    if let Some(CValue::Str(words)) = o.get("optimum") {
        if words.starts_with("not proven") || words.contains("within the searched region") {
            say(format!("the answer is {words}"));
        }
    }
    if let Some(CValue::Obj(r)) = o.get("rejection") {
        let count = match r.get("excluded_count") {
            Some(CValue::Num(n)) if *n >= 1.0 => fid_canon::format_number(*n).unwrap_or_default(),
            _ => String::new(),
        };
        if !count.is_empty() {
            let numbers: Vec<String> = match r.get("excluded") {
                Some(CValue::Arr(all)) => {
                    let number =
                        |v: &CValue| if let CValue::Num(n) = v { fid_canon::format_number(*n).ok() } else { None };
                    all.iter().filter_map(number).take(MAX_POINTS).collect()
                }
                _ => Vec::new(),
            };
            let more = if count.parse() == Ok(numbers.len()) { "" } else { ", ..." };
            let points = if count == "1" { "point was" } else { "points were" };
            let which = if numbers.is_empty() { String::new() } else { format!(": {}{more}", numbers.join(", ")) };
            say(format!("{count} {points} left out{which}"));
        }
        if let Some(CValue::Str(warning)) = r.get("warning") {
            say(warning.clone());
        }
    }
    if depth < 16 {
        o.values().for_each(|v| quiet(v, depth + 1, out));
    }
}

/// Replaces control characters (including newlines and escape sequences) and the characters that turn the
/// direction of the text, break a line or do not show, so untrusted text cannot forge extra lines, drive the
/// terminal, show in another order than it has or look like another text.
pub(crate) fn sanitize(s: &str) -> String {
    let hides = |c| {
        matches!(c, '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}'
            | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}'
            | '\u{2800}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFFB}'
            | '\u{E0000}'..='\u{E0FFF}')
    };
    let mut before = ' ';
    let mut rest = s.chars().peekable();
    let mut out = String::with_capacity(s.len());
    while let Some(c) = rest.next() {
        // Some languages write a mark that joins or parts two letters.
        let written = matches!(c, '\u{200C}' | '\u{200D}')
            && !before.is_ascii()
            && rest.peek().is_some_and(|next| !next.is_ascii() && !hides(*next));
        out.push(if (c.is_control() || hides(c)) && !written { '\u{fffd}' } else { c });
        before = c;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn the_summary_of_a_replay_comes_before_its_report() {
        let text = |s: &str| CValue::Str(s.to_owned());
        let of = |members: &[(&str, &str)]| {
            CValue::Obj(members.iter().map(|(k, v)| ((*k).to_owned(), text(v))).collect::<BTreeMap<_, _>>())
        };
        let report = of(&[("aggregate", "NOT_REPLAYABLE"), ("summary", "This program cannot repeat 3 entries")]);
        assert_eq!(replay_summary(&report), Some(&text("This program cannot repeat 3 entries")));
        assert_eq!(replay_summary(&of(&[("summary", "of something else")])), None);
    }
}
