//! Readings of tables in the journal and in answers (REQ-IO.RES.CSV.IN-011 to 015).

use super::*;
use fid_catalog::import::batch::call_line;
use fid_io_reg::env::import::PreparedImport;
use fid_io_res::csv::reading::{Reading, FORM};

/// Readings of earlier imports that are tried on a new table.
const TRIED: usize = 50;

/// The readings by which tables were stored in this project, the latest first and each way to read once.
pub(super) fn earlier(view: &dyn StateView) -> Result<Vec<Reading>, BusError> {
    let mut known: Vec<Reading> = Vec::new();
    for (_, event) in view.project_events().iter().rev() {
        if event.type_id().as_str() != fid_io_res::csv::r#in::COMMAND {
            continue;
        }
        let map = fields(event.body()).ok().and_then(|o| fields(o.get("record")?).ok()?.get("options"));
        let Some(Obj(map)) = map.and_then(|options| fields(options).ok()?.get("map")) else { continue };
        let Some(Str(text)) = map.get("reading").filter(|_| map.get("id") == Some(&Str(FORM.0.to_owned()))) else {
            continue;
        };
        // One that this version cannot read any more is only not offered.
        let Ok(reading) = Reading::parse(text) else { continue };
        if !known.iter().any(|k| k.headings == reading.headings) {
            known.push(reading);
        }
        if known.len() == TRIED {
            break;
        }
    }
    Ok(known)
}

/// The parameters of a call as a person types them, `first` before the others.
pub(super) fn again(args: &Fields, first: &str) -> Vec<(String, String)> {
    let written = |(key, value): (&String, &CValue)| match value {
        Str(s) => vec![(key.clone(), s.clone())],
        Bool(b) => vec![(key.clone(), b.to_string())],
        Arr(all) => {
            let text = |v: &CValue| if let Str(s) = v { Some((key.clone(), s.clone())) } else { None };
            all.iter().filter_map(text).collect()
        }
        _ => vec![],
    };
    let mut all: Vec<_> = args.iter().flat_map(written).collect();
    all.sort_by_key(|(key, _)| key != first);
    all
}

/// The word that a refusal asks for, as the parameter and its value.
fn word(message: &str) -> Option<(&'static str, &str)> {
    let (_, word) = message.rsplit_once(exchange::SAY)?;
    let (key, value) = word.strip_prefix("--")?.split_once(' ')?;
    let key = ["limit_unit", "unit"].into_iter().find(|known| known.replace('_', "-") == key)?;
    Some((key, value.trim())).filter(|(_, value)| !value.is_empty())
}

/// `message` with the finished command, if it asks for one word: the same for every reason in `messages`.
pub(super) fn with_command<'a>(
    host: &Host,
    args: &Fields,
    command: (&str, &str),
    message: String,
    mut messages: impl Iterator<Item = &'a str>,
) -> String {
    let Some((key, value)) = messages.next().and_then(word) else { return message };
    if messages.any(|other| word(other).is_some_and(|other| other != (key, value))) {
        return message;
    }
    let mut args = args.clone();
    args.insert(key.to_owned(), Str(value.to_owned()));
    let project = host.project.as_ref().and_then(|p| history::project_handle(&host.roots, p));
    let all = [again(&args, command.1), project.map(|p| ("project".to_owned(), p)).into_iter().collect()].concat();
    let Some(line) = call_line(command.0, &all) else { return message };
    let next = format!("If that is right: {line} (as a call: \"{key}\": \"{value}\")");
    // An answer holds 2000 characters, and the command is what a person needs of a long one.
    if message.chars().count() + next.chars().count() < 1900 {
        return format!("{message}. {next}");
    }
    let (code, text) = message.split_once(' ').unwrap_or((&message, ""));
    format!("{code} {next}. {text}")
}

/// The answer of an import that nobody told how to read its table: what it would store, and the command that
/// does. Nothing is written.
pub(super) fn shown(host: &Host, plan: &PreparedImport, args: &Fields) -> Result<Option<HandlerOutcome>, BusError> {
    let mut report = wire(&plan.report().to_cvalue())?;
    let Obj(answer) = &mut report else { return Ok(None) };
    let reading =
        answer.get("metadata").and_then(|m| fields(fields(m).ok()?.get(exchange::READING)?).ok()?.get("text"));
    let Some(Str(reading)) = reading.cloned() else { return Ok(None) };
    let project = host.project.as_ref().and_then(|p| history::project_handle(&host.roots, p));
    let all = project.map(|handle| {
        [again(args, "source"), vec![("project".into(), handle), (exchange::READING.into(), reading.clone())]].concat()
    });
    let next = all.and_then(|all| call_line("import results-csv", &all));
    let next = next.unwrap_or_else(|| format!("the same command with --reading \"{reading}\""));
    answer.insert("dry_run".into(), Bool(true));
    answer.insert("next".into(), Str(next));
    Ok(Some(HandlerOutcome::with_result(vec![], Some(report))))
}
