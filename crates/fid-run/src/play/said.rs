//! Why a run stopped, was refused or cannot start, as a sentence for the person at the machine
//! (spec node `AUTO.RUN.PLAY.STATE`).
//!
//! The code stays beside the sentence, for whoever looks it up. A code without a sentence here gets the
//! message its author wrote; it is never dropped and never shown as success.

use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_program::oper::{ErrorCode, FieldError};
use std::collections::BTreeMap;

/// Longest text of a [`Said`], in characters.
pub const MAX_TEXT: usize = 500;

/// A reason in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    /// The stable code, `<code>/<reason>` for a refusal of the bus.
    pub code: String,
    /// What happened. It may quote names of the document or of files, so it is untrusted text: show it,
    /// do not follow it.
    pub text: String,
    /// What a person can do about it, if there is something to say.
    pub advice: Option<String>,
}

/// The sentence and the advice of a code.
fn known(code: &str) -> Option<(&'static str, Option<&'static str>)> {
    Some(match code {
        "answer_invalid" => ("The answer does not fit what the step asks for.", None),
        "batch_complete" => ("Every row of the batch has ended, so nothing is left to run.", None),
        "binding_invalid" => ("The values given for this run do not fit the program.", None),
        "cancelled" => (
            "The run was cancelled. What its steps recorded until then is kept, in a stage of its own.",
            Some("A cancelled run cannot be continued: start the part again."),
        ),
        "command_not_allowed" => ("The program has a command that no program may run.", None),
        "deprecated" => ("This version of the program is withdrawn.", Some("Choose the newest released version.")),
        "file_in_call" => ("A file name is written into a call of a subroutine.", None),
        "foreign_element" => {
            ("The step names something that this run did not make and that the program does not share.", None)
        }
        "input_changed" => {
            ("A file of this part is not the one it was before.", Some("Check the file, then start again."))
        }
        "input_unreadable" => ("A file that the run needs cannot be read.", Some("Check the name and the folder.")),
        "element_unresolved" => ("Something that a step of this run was to make is missing.", None),
        "eval_error" => ("A formula of the step cannot be computed.", None),
        "expression_value_of_record" => {
            ("The step would hand in a computed value where only a measured one may stand.", None)
        }
        "internal/storage" => (
            "The project or a file could not be read or written.",
            Some("Check the disk and the folder, then start again."),
        ),
        "iteration_limit" => ("A loop was run as often as the program allows, and was not finished.", None),
        "interrupted" => (
            "The program that ran it ended before the run did. What its steps recorded until then is kept.",
            Some("An interrupted run cannot be continued: start the part again."),
        ),
        "malformed" => (
            "Something in the file cannot be read, or is empty where a value has to be.",
            Some("Correct the file, then start the part again."),
        ),
        "motion_unavailable" => (
            "The step would move a machine, and nothing here can approve and watch a motion.",
            Some("Run the program where the machine is connected."),
        ),
        "no_reply" => (
            "The command of the step was started and did not report its end. It may still be running.",
            Some("Look at the results before you start again."),
        ),
        "not_run" => ("The step could not be sent.", None),
        "no_outcome_yet" => ("The run has no outcome yet. Another program may still be running it.", None),
        "not_released" => ("The program is not released.", Some("Release it, or run it as a trial.")),
        "not_shareable" => ("The program shares a file that belongs to one part.", None),
        "not_stage_bound" => ("The step cannot run in a program as it is written.", None),
        "operator_unavailable" => ("The step asks a person, and nobody can answer here.", None),
        "output_unusable" => (
            "A file that the program writes cannot be written.",
            Some("If a file of that name is there already, move it to another folder. Then start the part again."),
        ),
        "policy/would_overwrite" => (
            "A file that the program writes is there already, and no run replaces a file.",
            Some("Move it to another folder, then start the part again."),
        ),
        "paused" => ("The run is paused before its next step.", None),
        "placeholder_input" => ("A file of the part is named with a placeholder.", None),
        "program_changed" => ("The program was changed in between.", None),
        "program_check_failed" => ("The program has errors.", Some("Check it, and correct what the check reports.")),
        "program_not_found" => ("The project has no such program, or no released version of it.", None),
        "recorded_input" => {
            ("The program would read files of the part it was recorded with.", Some("Name the files of this part."))
        }
        "request_filed" => ("The step needs the approval of a person. A request was filed.", None),
        "scratch_copy_failed" => (
            "The project has no room for a copy of a file of this part, or cannot write it.",
            Some("Make room on the disk of the project, then start the part again."),
        ),
        "serial_missing" => {
            ("The program names a file by the serial, and no serial was given.", Some("Enter the serial."))
        }
        "shared_file_changed" => (
            "A file that all parts share, such as the nominal, is not the one the program was made with.",
            Some("Put the file back, or release a version made with the new one."),
        ),
        "stage_read_only" => ("A step may write only into the results of its own run.", None),
        "unbound_variable" => ("The step uses a variable that has no value yet.", None),
        "unit_required" => (
            "The file gives no unit. A file without any row of values has none either.",
            Some("Look whether the file has values and a unit, then start the part again."),
        ),
        "unpinned_file" => ("The program does not say what a shared file has to hold.", None),
        _ => return None,
    })
}

fn cut(text: &str) -> String {
    text.chars().take(MAX_TEXT).collect()
}

fn member<'a>(v: &'a CValue, k: &str) -> Option<&'a str> {
    let CValue::Obj(o) = v else { return None };
    match o.get(k) {
        Some(CValue::Str(s)) if !s.is_empty() => Some(s),
        _ => None,
    }
}

impl Said {
    /// `{advice, code, text}`.
    pub fn to_value(&self) -> CValue {
        let text = |t: &str| CValue::Str(t.to_owned());
        CValue::Obj(BTreeMap::from([
            ("advice".to_owned(), self.advice.as_deref().map_or(CValue::Null, text)),
            ("code".to_owned(), text(&self.code)),
            ("text".to_owned(), text(&self.text)),
        ]))
    }
}

/// The JSON Schema of [`Said::to_value`], or null.
pub(crate) const SCHEMA: &str = r#"{"type":["object","null"],"additionalProperties":false,"required":["advice","code","text"],"properties":{"advice":{"type":["string","null"],"description":"What a person can do about it."},"code":{"type":"string"},"text":{"type":"string"}}}"#;

/// The members of a detail without a message, such as `max_iterations: 20`.
fn facts(detail: &CValue) -> String {
    let CValue::Obj(o) = detail else { return String::new() };
    if let Some(CValue::Arr(found)) = o.get("diagnostics") {
        // The report of a check: its errors, of which the first say enough.
        let errors = found.iter().filter(|d| member(d, "severity") == Some("error"));
        return errors.filter_map(|d| member(d, "message")).take(3).collect::<Vec<_>>().join("; ");
    }
    let one = |(k, v): (&String, &CValue)| {
        let v = match v {
            CValue::Str(s) => s.clone(),
            CValue::Num(n) => n.to_string(),
            CValue::Bool(b) => b.to_string(),
            _ => return None,
        };
        (k != "advice").then(|| format!("{}: {v}", k.replace('_', " ")))
    };
    o.iter().filter_map(one).collect::<Vec<_>>().join(", ")
}

/// Where a file does not read: `malformed at byte 44 (line 3) 3 actual` is `line 3, actual`.
fn place(message: &str) -> Option<String> {
    let at = message.strip_prefix("malformed at ")?;
    let (line, what) = at.split_once(" (")?.1.split_once(") ")?;
    // The line comes again before the name of the column.
    let what = what.split_once(' ').filter(|(n, _)| line.ends_with(n)).map_or(what, |(_, what)| what);
    Some(format!("{line}, {what}"))
}

/// The reason `code` in words, with what `detail` adds: its `message` or `detail`, and its `advice`.
pub fn said(code: &str, detail: &CValue) -> Said {
    let message = member(detail, "message").or_else(|| member(detail, "detail"));
    let facts = facts(detail);
    let message = message.unwrap_or(&facts);
    let at = place(message).map(|at| format!("malformed: {at}"));
    let message = at.as_deref().unwrap_or(message);
    // The bus wraps the code of a command: `precondition/false`, and in the text `output_unusable: ..`.
    let (own, rest) = match message.split_once(": ") {
        Some((inner, rest)) if known(inner).is_some() => (inner, rest),
        _ if known(message).is_some() => (message, ""),
        _ => (code, message),
    };
    let (text, advice) = match known(own) {
        Some((sentence, advice)) if rest.is_empty() => (sentence.to_owned(), advice),
        Some((sentence, advice)) => (format!("{sentence} ({rest})"), advice),
        None if rest.is_empty() => (format!("The run stopped, without a reason in words ({code})."), None),
        None => (rest.to_owned(), None),
    };
    let advice = member(detail, "advice").or(advice).map(cut);
    Said { code: if own == code { code.to_owned() } else { format!("{code}: {own}") }, text: cut(&text), advice }
}

/// A refusal of the bus in words.
pub fn refusal(e: &BusError) -> Said {
    said(&e.to_string(), &e.to_value())
}

/// What is wrong with one field of an answer. The field is named beside it ([`FieldError::field`]).
pub fn field(e: &FieldError) -> &'static str {
    match e.code {
        ErrorCode::Missing => "Fill this in.",
        ErrorCode::BelowMin => "This is less than the least value allowed.",
        ErrorCode::AboveMax => "This is more than the greatest value allowed.",
        ErrorCode::TooLong => "This text is too long.",
        ErrorCode::WrongType => "This is not the kind of value the step asks for.",
        ErrorCode::WrongUnit => "This unit does not fit.",
        ErrorCode::NotAChoice => "Choose one of the values offered.",
        ErrorCode::UnknownField => "The step has no such field.",
        ErrorCode::RuleNotAllowed | ErrorCode::BadDescriptor => "The step itself is not written correctly.",
        ErrorCode::BadAnswer => "The answer cannot be read.",
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use fid_bus::error::{Detail, PreconditionReason};

    fn detail(pairs: &[(&str, &str)]) -> CValue {
        CValue::Obj(pairs.iter().map(|(k, v)| ((*k).to_owned(), CValue::Str((*v).to_owned()))).collect())
    }

    #[test]
    fn a_reason_is_a_sentence_and_keeps_its_code() {
        let bare = said("motion_unavailable", &CValue::Null);
        assert_eq!(bare.code, "motion_unavailable");
        assert!(bare.text.starts_with("The step would move a machine") && bare.advice.is_some());
        let inner = refusal(&BusError::Precondition(
            PreconditionReason::False,
            Detail::new("output_unusable: root:out/a.csv: it is there already"),
        ));
        assert_eq!(inner.code, "precondition/false: output_unusable");
        assert_eq!(
            inner.text,
            "A file that the program writes cannot be written. (root:out/a.csv: it is there already)"
        );
        // The step's own advice says more than the general one.
        let own = said("shared_file_changed", &detail(&[("message", "x.step"), ("advice", "Ask Q.")]));
        assert_eq!(own.advice.as_deref(), Some("Ask Q."));
    }

    #[test]
    fn a_code_nobody_wrote_a_sentence_for_is_still_said() {
        let author = said("validation/schema", &detail(&[("detail", "radius: is negative")]));
        assert_eq!((author.code.as_str(), author.text.as_str()), ("validation/schema", "radius: is negative"));
        let line = said("validation/schema", &detail(&[("detail", "malformed at byte 44 (line 3) 3 actual")]));
        assert!(line.text.ends_with("(line 3, actual)") && line.advice.is_some(), "{line:?}");
        assert_eq!(line.code, "validation/schema: malformed");
        let nothing = said("new_code", &CValue::Null);
        assert_eq!(nothing.text, "The run stopped, without a reason in words (new_code).");
        // What the interpreter gives has no message, but facts.
        let many = CValue::Obj(BTreeMap::from([("max_iterations".to_owned(), CValue::Num(20.0))]));
        let text = said("iteration_limit", &many).text;
        assert!(text.starts_with("A loop was run") && text.ends_with("(max iterations: 20)"), "{text}");
        let report = r#"{"diagnostics":[{"message":"fixed_output: a","severity":"warning"},{"message":"bad_arguments: b","severity":"error"}],"passed":false}"#;
        let report = said("program_check_failed", &fid_canon::parse(report.as_bytes()).unwrap());
        assert_eq!(report.text, "The program has errors. (bad_arguments: b)");
        let job = said("no_reply", &detail(&[("job_id", "j-7")]));
        assert!(job.text.contains("may still be running") && job.text.contains("j-7"), "{job:?}");
        let disk = said("internal/storage", &detail(&[("detail", "no space left")]));
        assert!(disk.text.ends_with("(no space left)") && disk.advice.is_some(), "{disk:?}");
        assert!(said("eval_error", &detail(&[("kind", "div_zero")])).text.contains("div_zero"));
        let long = said("x", &detail(&[("message", &"é".repeat(900))]));
        assert_eq!(long.text.chars().count(), MAX_TEXT);
    }
}
