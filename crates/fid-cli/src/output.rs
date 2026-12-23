//! The single output sink (spec node AUTO.CLI.OUT, REQ-AUTO.CLI.OUT-001 and -004).
//!
//! An [`Output`] owns stdout until the final envelope is ready: logs, warnings and
//! progress can only reach stderr, and the one stdout write happens in
//! [`Output::finish`], which consumes the sink.

use crate::exit::ExitCode;
use fid_canon::{to_canonical_bytes, CValue};
use fid_surface::{valid_command_id, Envelope, ErrorCode, Outcome};
use std::collections::BTreeMap;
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
            && matches!(&env.result, Some(CValue::Obj(fields))
                if matches!(fields.get("outcome"),Some(CValue::Str(status)) if status=="failed"))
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
/// `error[<code>]: <message>` when failed, `job:` / `request:` when present, the summary of a replay,
/// one line for each project that the result is about, what the report of an import or export says, one thing on a
/// line, and the result as canonical JSON. What a person must not miss in the result follows on lines
/// of its own ([`notices`]). Characters that are not seen are written as escapes.
pub fn render_human(env: &Envelope) -> String {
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
    if env.outcome == Outcome::DryRun {
        s.push_str("nothing was changed: this was a dry run\n");
        if let Some(CValue::Obj(shown)) = &env.result {
            shown.get("answer").into_iter().for_each(|answer| report_lines(answer, &mut s));
        }
    }
    if let Some(r) = env.result.as_ref().filter(|r| !file_lines(r, &mut s)) {
        if let Some(CValue::Str(summary)) = replay_summary(r) {
            s.push_str(&format!("summary: {}\n", sanitize(summary)));
        }
        for line in project_lines(r) {
            s.push_str(&format!("{}\n", sanitize(&line)));
        }
        report_lines(r, &mut s);
        if let Ok(b) = to_canonical_bytes(r) {
            s.push_str(&format!("result: {}\n", visible_json(&String::from_utf8_lossy(&b))));
        }
        notices(r, &mut s);
    }
    s
}

/// Whether a result is the report of an import or export (`IO.REG.REPORT`).
fn is_report(result: &BTreeMap<String, CValue>) -> bool {
    result.contains_key("created") || result.contains_key("warnings_total")
}

/// The lines of an import or export report (`IO.REG.REPORT`): the totals, what was left out and the
/// warnings. Another result has none of these fields.
fn report_lines(result: &CValue, out: &mut String) {
    let CValue::Obj(report) = result else { return };
    // A comparison has its warnings in its own report.
    let report = match report.get("report") {
        Some(CValue::Obj(inner)) if !is_report(report) => inner,
        _ if !is_report(report) => return,
        _ => report,
    };
    let text = |v: Option<&CValue>| match v {
        Some(CValue::Str(s)) => untrusted(s),
        Some(CValue::U64(n)) => n.to_string(),
        _ => String::new(),
    };
    if let Some(CValue::Arr(made)) = report.get("created") {
        created_lines(made, out);
    }
    if let Some(CValue::Obj(counts)) = report.get("entity_counts") {
        for (kind, n) in counts {
            out.push_str(&format!("{}: {}\n", sanitize(kind), text(Some(n))));
        }
    }
    if let Some(CValue::Arr(notes)) = report.get("notes") {
        for note in notes {
            out.push_str(&format!("{}\n", text(Some(note))));
        }
    }
    if let Some(CValue::Obj(known)) = report.get("metadata") {
        for (key, said) in known.iter().take(MAX_WARNINGS) {
            if let CValue::Obj(said) = said {
                out.push_str(&format!("{}: {}\n", sanitize(&key.replace('_', " ")), text(said.get("text"))));
            }
        }
    }
    if let Some(CValue::Arr(names)) = report.get("lossy") {
        for name in names {
            out.push_str(&format!("not written: {}\n", text(Some(name))));
        }
    }
    for (list, total, line, code) in
        [("dropped", "dropped_total", "left out", "reason"), ("warnings", "warnings_total", "warning", "code")]
    {
        let Some(CValue::Arr(items)) = report.get(list) else { continue };
        for item in items {
            let CValue::Obj(item) = item else { continue };
            let detail = match item.get("detail") {
                Some(CValue::Obj(d)) => text(d.get("text")),
                _ => String::new(),
            };
            let at = match item.get("pos") {
                Some(CValue::Obj(p)) if matches!(p.get("line"), Some(CValue::Num(_) | CValue::U64(_))) => {
                    match p.get("line") {
                        Some(CValue::Num(n)) => format!("line {n}"),
                        n => format!("line {}", text(n)),
                    }
                }
                _ => String::new(),
            };
            let words = [text(item.get("kind")), detail, at];
            let words: Vec<&str> = words.iter().map(String::as_str).filter(|w| !w.is_empty()).collect();
            out.push_str(&format!("{line}[{}]: {}\n", text(item.get(code)), words.join(", ")));
        }
        let all = text(report.get(total)).parse().unwrap_or(0u64);
        let more = all.saturating_sub(items.len() as u64);
        if more > 0 {
            out.push_str(&format!("{line}: {more} more\n"));
        }
    }
}

/// The table of `import.list_files@1`, in place of its JSON; false for any other result.
fn file_lines(result: &CValue, out: &mut String) -> bool {
    let CValue::Obj(answer) = result else { return false };
    let rows = |key: &str| match answer.get(key) {
        Some(CValue::Arr(items)) => Some(items),
        _ => None,
    };
    let (Some(files), Some(folders), Some(notes), true) =
        (rows("files"), rows("folders"), rows("notes"), answer.contains_key("kinds_from"))
    else {
        return false;
    };
    let field = |item: &CValue, key: &str| match item {
        CValue::Obj(o) => match o.get(key) {
            Some(CValue::Str(s)) => Some(untrusted(s)),
            Some(CValue::Arr(all)) => {
                let all = all.iter().filter_map(|v| if let CValue::Str(s) = v { Some(untrusted(s)) } else { None });
                Some(all.collect::<Vec<_>>().join(" or "))
            }
            _ => None,
        },
        _ => None,
    };
    let word = |item: &CValue, key: &str| field(item, key).unwrap_or_default();
    let mut table = Vec::new();
    for item in folders {
        let mut name = word(item, "folder");
        if let Some(why) = field(item, "reason") {
            name.push_str(&format!(" ({why})"));
        }
        table.push(["folder".into(), String::new(), String::new(), name]);
    }
    let mut readable = false;
    for item in files {
        let size = field(item, "size").and_then(|b| b.parse().ok()).map(size).unwrap_or_default();
        let changed = word(item, "modified").replace('T', " ").replace('Z', " UTC");
        let (kind, name) = match field(item, "handle") {
            Some(handle) => {
                readable = true;
                let more = field(item, "other_kinds").map(|k| format!(" or {k}")).unwrap_or_default();
                (word(item, "kind") + &more, handle)
            }
            None => {
                let name = format!("{}/{} ({})", word(item, "folder"), word(item, "name"), word(item, "reason"));
                ("not readable".into(), name)
            }
        };
        table.push([kind, size, changed, name]);
    }
    if !table.is_empty() {
        table.insert(0, ["KIND", "SIZE", "CHANGED", "FILE"].map(String::from));
    }
    let widths = [0, 1, 2].map(|k: usize| table.iter().map(|row| row[k].chars().count()).max().unwrap_or(0));
    for [kind, size, changed, name] in &table {
        let [a, b, c] = widths;
        out.push_str(&format!("{kind:a$}  {size:>b$}  {changed:c$}  {name}\n"));
    }
    for note in notes {
        if let CValue::Str(note) = note {
            out.push_str(&format!("{}\n", sanitize(note)));
        }
    }
    if readable {
        // Words in capitals stand for what is in that column of the table.
        out.push_str("next: fid import KIND --source FILE\n");
    }
    true
}

/// A size for a person, with one decimal from a thousand bytes on.
fn size(bytes: u64) -> String {
    let steps = [(1_000_000_000, "GB"), (1_000_000, "MB"), (1000, "kB")];
    match steps.into_iter().find(|(one, _)| bytes >= *one) {
        Some((one, unit)) => format!("{}.{} {unit}", bytes / one, bytes % one * 10 / one),
        None => format!("{bytes} B"),
    }
}

/// How large a new element is: `, 1200 points, 40 x 30 x 5.25 mm`.
fn size_of(item: &CValue) -> String {
    let CValue::Obj(o) = item else { return String::new() };
    let mut out = String::new();
    for (one, many) in [("point", "points"), ("triangle", "triangles"), ("face", "faces")] {
        if let Some(CValue::Str(n)) = o.get(many) {
            out.push_str(&format!(", {} {}", untrusted(n), if n == "1" { one } else { many }));
        }
    }
    if let Some(CValue::Str(extent)) = o.get("extent_text") {
        out.push_str(&format!(", {}", untrusted(extent)));
    }
    out
}

/// How many new elements have a line of their own.
const NAMED: usize = 20;

/// Whether the import found that a comparison with the element is refused.
fn refused(item: &CValue) -> bool {
    matches!(item, CValue::Obj(o) if o.get("comparable") == Some(&CValue::Bool(false)))
}

/// The new elements of an import with the IDs that the next command needs, and that command.
fn created_lines(made: &[CValue], out: &mut String) {
    let raw = |item: &CValue, key: &str| match item {
        CValue::Obj(o) => match o.get(key) {
            Some(CValue::Str(s)) => s.clone(),
            _ => String::new(),
        },
        _ => String::new(),
    };
    let field = |item: &CValue, key: &str| untrusted(&raw(item, key));
    for item in made.iter().take(NAMED) {
        let kind = field(item, "type");
        let kind = match kind.as_str() {
            "geo.mesh" => "mesh",
            "geo.point_set" => "point cloud",
            "geo.cad_body" => "CAD body",
            "qif.document" => "QIF document",
            "qif.entity" => "QIF entity",
            "results.transcription_record" => "results record",
            "results.transcribed_result" => "result",
            other => other,
        };
        let (role, more) = match raw(item, "role").as_str() {
            "nominal" => ("nominal ", ""),
            "actual" => ("measured ", ""),
            "not_stated" => ("", ", role not stated"),
            _ => ("", ""),
        };
        let more = if refused(item) { ", CANNOT BE COMPARED WITH: the warnings say why" } else { more };
        let name = quoted(&raw(item, "name"));
        out.push_str(&format!("created {role}{kind} {name} (ID {}){}{more}\n", field(item, "id"), size_of(item)));
    }
    if made.len() > NAMED {
        out.push_str(&format!("created: {} more, with their IDs under --json\n", made.len() - NAMED));
    }
    // Words in capitals stand for what the person has to fill in.
    let compare = |actual: &str, nominal: &str| {
        format!(
            "fid compare surface-cad --actual {actual} --nominal {nominal} --alignment ALIGNMENT \
             --method shortest --max-distance \"1 mm\" --max-angle \"45 deg\""
        )
    };
    // A file with a part often has single surfaces beside it: the body with the most faces is the part, and
    // when that one cannot be compared with, one of the others is no answer.
    let faces = |item: &CValue| raw(item, "faces").parse::<u64>().unwrap_or(0);
    let part = made.iter().filter(|item| raw(item, "type") == "geo.cad_body").map(faces).max();
    let part = made.iter().position(|item| raw(item, "type") == "geo.cad_body" && Some(faces(item)) == part);
    let other = |i: usize| part.is_some_and(|p| p != i) && raw(&made[i], "type") == "geo.cad_body";
    let next = made.iter().enumerate().filter(|(i, item)| !refused(item) && !other(*i)).find_map(|(_, item)| {
        let id = field(item, "id");
        match (field(item, "type").as_str(), raw(item, "role").as_str()) {
            ("geo.cad_body", _) | ("geo.mesh", "nominal") => Some(compare("SCAN", &id)),
            // Points have no surface to compare with.
            ("geo.point_set", "nominal") => None,
            ("geo.mesh" | "geo.point_set", "actual") => Some(compare(&id, "NOMINAL")),
            // Which of the two is right depends on what nobody has said.
            ("geo.mesh", _) => {
                Some(format!("{} (a scan)\nnext: {} (the design)", compare(&id, "NOMINAL"), compare("SCAN", &id)))
            }
            ("geo.point_set", _) => Some(compare(&id, "NOMINAL")),
            ("qif.document", _) => Some(format!("fid export qif-json --source {id} --target root:FOLDER/FILE.json")),
            _ => None,
        }
    });
    if made.iter().any(|item| raw(item, "role") == "not_stated") {
        out.push_str(
            "say what it is when you import it: --role actual for a scan, --role nominal for the design. Without that \
             nothing stops a comparison the wrong way round\n",
        );
    }
    if let Some(next) = next {
        out.push_str(&format!("next: {next}\n"));
    }
}

/// Whether a character is not seen, or changes how the text around it is shown.
fn hidden(c: char) -> bool {
    c.is_control() || fid_types::text::is_forbidden_char(c)
}

/// Writes hidden characters (newlines, escape sequences, marks that turn the direction of text) as
/// `\u{..}`, so that no text can forge a line or drive the terminal.
fn sanitize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if hidden(c) {
            out.push_str(&format!("\\u{{{:x}}}", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    out
}

/// The same for text of a file, where `\` is written twice: what is shown stands for one text only.
fn untrusted(s: &str) -> String {
    sanitize(&s.replace('\\', "\\\\"))
}

/// The same in quotes, which the text cannot end.
fn quoted(s: &str) -> String {
    format!("\"{}\"", untrusted(s).replace('"', "\\\""))
}

/// Canonical JSON with its hidden characters as JSON escapes. They only occur inside of strings.
fn visible_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if hidden(c) {
            for unit in c.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        } else {
            out.push(c);
        }
    }
    out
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
/// `warning: <text>` for each of its `warnings`.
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
    // Those of an import or export are with the rest of its report.
    let Some(CValue::Arr(warnings)) = o.get("warnings").filter(|_| !is_report(o)) else { return };
    for w in warnings.iter().take(MAX_WARNINGS) {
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
        s.push_str(&format!("warning: {}\n", said.unwrap_or_else(raw)));
    }
    if let Some(more @ 1..) = warnings.len().checked_sub(MAX_WARNINGS) {
        s.push_str(&format!("warning: and {more} more, in the result\n"));
    }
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
