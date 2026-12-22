//! `fid import results-csv` and `fid stats import-history` for a person at a terminal (REQ-IO.RES.CSV.IN-014).
//!
//! Without a map the import stores nothing and answers with its reading of the table. Here that answer becomes
//! a page that a person can check, and one question. Yes runs the import again with exactly that reading, so
//! what is stored is what was shown. A script, an AI client and `--json` never come here.

use fid_canon::CValue::{self, Arr, Obj, Str};
use fid_surface::Envelope;
use std::io::{BufRead, Read as _, Write};
use std::time::{Duration, Instant};

/// What the caller decides with a flag, so that there is nothing to ask.
const DECIDED: [&str; 7] =
    ["--reading", "--map", "--builtin-map", "--params", "--json", "--dry-run", "--confirm-human"];

/// Whether these arguments are an import that may end in a question.
pub fn may_ask(args: &[String]) -> bool {
    let command =
        matches!(args, [a, b, ..] if a == "import" && b == "results-csv" || a == "stats" && b == "import-history");
    let decided = |arg: &String| DECIDED.iter().any(|flag| arg == flag || arg.starts_with(&format!("{flag}=")));
    command && !args.iter().any(decided)
}

fn get<'a>(v: &'a CValue, path: &[&str]) -> Option<&'a CValue> {
    path.iter().try_fold(v, |v, key| if let Obj(o) = v { o.get(*key) } else { None })
}
fn text<'a>(v: &'a CValue, path: &[&str]) -> Option<&'a str> {
    if let Str(s) = get(v, path)? {
        Some(s)
    } else {
        None
    }
}
fn list<'a>(v: &'a CValue, path: &[&str]) -> &'a [CValue] {
    if let Some(Arr(all)) = get(v, path) {
        all
    } else {
        &[]
    }
}

/// Text of a file on a terminal: nothing that moves or turns what stands around it.
fn plain(text: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    text.chars().map(|c| if hidden(c) { '\u{fffd}' } else { c }).collect()
}

/// What the program noticed, and rows as they would be stored.
fn section(lines: &mut Vec<String>, notes: &[(&str, &str)], rows: &[&str]) {
    for (code, note) in notes {
        let what = if *code == "columns_recognised" { "read as".to_owned() } else { code.replace('_', " ") };
        lines.push(format!("  {}: {}", plain(&what), plain(note)));
    }
    lines.push("  As it would be stored:".to_owned());
    lines.extend(rows.iter().map(|row| format!("    {}", plain(row))));
}

/// The answer of an import that stored nothing.
struct Page {
    lines: Vec<String>,
    readings: Vec<String>,
    results: String,
}

fn page(result: &CValue) -> Option<Page> {
    let mut lines = Vec::new();
    if let Some(reading) = text(result, &["metadata", "reading", "text"]) {
        let warnings = list(result, &["warnings"]).iter();
        let all = warnings.filter_map(|w| Some((text(w, &["code"])?, text(w, &["detail", "text"])?)));
        let (rows, notes): (Vec<_>, Vec<_>) = all.partition(|(code, _)| *code == "as_it_would_be_stored");
        section(&mut lines, &notes, &rows.into_iter().map(|(_, row)| row).collect::<Vec<_>>());
        let dropped = list(result, &["dropped"]);
        if !dropped.is_empty() {
            let total = text(result, &["dropped_total"]).unwrap_or("?");
            lines.push(format!("  {total} rows cannot be read and are left out:"));
            let rows = dropped.iter().take(10).filter_map(|d| text(d, &["detail", "text"]));
            lines.extend(rows.map(|row| format!("    {}", plain(row))));
        }
        let results = text(result, &["metadata", "results", "text"]).unwrap_or("?").to_owned();
        return Some(Page { lines, readings: vec![reading.to_owned()], results });
    }
    let kinds = list(result, &["readings"]);
    if kinds.is_empty() {
        return None;
    }
    let (mut readings, mut results) = (Vec::new(), 0_usize);
    for kind in kinds {
        let of = |key: &str| text(kind, &[key]).unwrap_or("?");
        let all = |key: &str| list(kind, &[key]).iter().filter_map(|v| text(v, &[])).collect::<Vec<_>>();
        lines.push(format!(
            "{}: {} files are read like it, {} results",
            plain(of("first")),
            of("files"),
            of("results")
        ));
        let warnings = all("warnings");
        let notes: Vec<_> = warnings.iter().filter_map(|w| w.split_once(": ")).collect();
        section(&mut lines, &notes, &all("as_it_would_be_stored"));
        readings.push(of("reading").to_owned());
        results = results.saturating_add(of("results").parse().unwrap_or(0));
    }
    for (key, what) in [("faulty", "cannot be read"), ("changed", "has changed since it was imported, and is left out")]
    {
        for file in list(result, &[key]) {
            let name = text(file, &["file"]).or_else(|| text(file, &[])).unwrap_or("?");
            let why = text(file, &["reason"]).map(|why| format!(": {why}")).unwrap_or_default();
            lines.push(plain(&format!("{name} {what}{why}")));
        }
    }
    Some(Page { lines, readings, results: results.to_string() })
}

/// What a person decided about an answer.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// The answer has nothing to decide.
    Nothing,
    Keep,
    /// Run the command again with these arguments added.
    Store(Vec<String>),
}

/// Where a person is asked.
pub struct Terminal<'a> {
    pub input: &'a mut dyn BufRead,
    pub out: &'a mut dyn Write,
    /// Forgets what was typed before the question stands there, as far as the system can.
    pub forget: &'a mut dyn FnMut(),
    /// Nobody reads the question and answers it in this time: such a line was typed before it.
    pub too_quick: Duration,
}

impl<'a> Terminal<'a> {
    pub fn new(input: &'a mut dyn BufRead, out: &'a mut dyn Write, forget: &'a mut dyn FnMut()) -> Terminal<'a> {
        // Where typed keys cannot be forgotten, the time tells them.
        let too_quick = if cfg!(unix) { Duration::ZERO } else { Duration::from_millis(150) };
        Terminal { input, out, forget, too_quick }
    }
}

/// Forgets the keys that wait at the terminal of the standard input.
pub fn forget_typed() {
    #[cfg(unix)]
    let _ = rustix::termios::tcflush(std::io::stdin(), rustix::termios::QueueSelector::IFlush);
}

/// Shows how a table was read, and asks once whether to store it like this.
pub fn ask(answer: &Envelope, terminal: Terminal<'_>) -> std::io::Result<Decision> {
    let Terminal { input, out, forget, too_quick } = terminal;
    let Some(result) = answer.result.as_ref() else { return Ok(Decision::Nothing) };
    let Some(page) = page(result) else { return Ok(Decision::Nothing) };
    writeln!(out, "Nothing is stored yet. This is how the table is read:")?;
    for line in &page.lines {
        writeln!(out, "{line}")?;
    }
    let mut line = String::new();
    loop {
        forget();
        write!(out, "{} results. Store them like this? [y/N] ", page.results)?;
        out.flush()?;
        let asked = Instant::now();
        line.clear();
        // The end of the input is no yes.
        let read = (&mut *input).take(100).read_line(&mut line)?;
        if read == 0 || asked.elapsed() >= too_quick {
            break;
        }
        writeln!(out, "This was typed before the question and does not count.")?;
    }
    if matches!(line.trim().to_lowercase().as_str(), "y" | "yes" | "j" | "ja") {
        return Ok(Decision::Store(page.readings.into_iter().flat_map(|r| ["--reading".to_owned(), r]).collect()));
    }
    writeln!(out, "Nothing was stored. If a column is read wrongly, change its number in the reading and run:")?;
    writeln!(out, "  {}", plain(text(result, &["next"]).unwrap_or("the same command with --reading")))?;
    Ok(Decision::Keep)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn only_an_import_that_nothing_decided_can_ask() {
        assert!(may_ask(&args("import results-csv --source root:in/a.csv")));
        assert!(may_ask(&args("stats import-history --folder root:in/h")));
        for line in [
            "import results-dmis --source root:in/a.dmo",
            "import results-csv --source root:in/a.csv --json",
            "import results-csv --source root:in/a.csv --map=root:in/m.json",
            "import results-csv --dry-run",
            "import results-csv --reading x",
            "import",
        ] {
            assert!(!may_ask(&args(line)), "{line}");
        }
    }

    fn at_once<'a>(input: &'a mut dyn BufRead, out: &'a mut dyn Write) -> Terminal<'a> {
        Terminal { input, out, forget: Box::leak(Box::new(|| ())), too_quick: Duration::ZERO }
    }

    #[test]
    fn what_was_typed_before_the_question_does_not_count() {
        let mut out = Vec::new();
        let mut input = "y\ny\n".as_bytes();
        let slow = Terminal { too_quick: Duration::from_secs(60), ..at_once(&mut input, &mut out) };
        assert_eq!(ask(&answer(), slow).unwrap(), Decision::Keep);
        assert_eq!(String::from_utf8(out).unwrap().matches("does not count").count(), 2);
    }

    fn answer() -> Envelope {
        let result = r#"{"metadata":{"reading":{"text":"file=1,actual=2","truncated":false},"results":{"text":"3","truncated":false}},"next":"fid import results-csv --reading \"file=1,actual=2\"","warnings":[{"code":"columns_recognised","detail":{"text":"\"Ist\" as measured value","truncated":false},"pos":null},{"code":"as_it_would_be_stored","detail":{"text":"line 2: D\u001b[2J1: measured 5 mm","truncated":false},"pos":null}]}"#;
        let mut answer = Envelope::failed("import.results_csv@1", fid_surface::ErrorCode::InternalError, "", None);
        answer.result = Some(fid_canon::parse(result.as_bytes()).unwrap());
        answer
    }

    fn answered(input: &str) -> (Decision, String) {
        let answer = answer();
        let mut out = Vec::new();
        let decision = ask(&answer, at_once(&mut input.as_bytes(), &mut out)).unwrap();
        (decision, String::from_utf8(out).unwrap())
    }

    #[test]
    fn only_yes_stores() {
        for yes in ["y\n", "Y\r\n", "yes\n", "ja", " y "] {
            let store = Decision::Store(vec!["--reading".into(), "file=1,actual=2".into()]);
            assert_eq!(answered(yes).0, store, "{yes:?}");
        }
        for no in ["", "\n", "n\n", "no\n", "maybe\n", "yy\n", "\u{0}y\n"] {
            let (decision, out) = answered(no);
            assert_eq!(decision, Decision::Keep, "{no:?}");
            assert!(out.contains("Nothing was stored") && out.contains("--reading \"file=1,actual=2\""), "{out}");
        }
        let (_, out) = answered("y\n");
        assert!(out.contains("read as: \"Ist\" as measured value") && out.contains("3 results. Store them"), "{out}");
        assert!(!out.contains('\u{1b}'), "a file cannot write on the terminal");
    }

    #[test]
    fn an_answer_without_a_reading_asks_nothing() {
        let answer = Envelope::failed("x", fid_surface::ErrorCode::InternalError, "", None);
        let mut out = Vec::new();
        assert_eq!(ask(&answer, at_once(&mut "y".as_bytes(), &mut out)).unwrap(), Decision::Nothing);
        assert!(out.is_empty());
    }
}
