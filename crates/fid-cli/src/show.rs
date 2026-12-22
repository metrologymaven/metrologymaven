//! A result as a person reads it at a terminal (REQ-AUTO.CLI.OUT-008 to -011): lines of "what: value" and
//! tables, for any command alike. Nothing here knows a command: what is shown follows from the shape of the
//! result, after [`crate::units::readable`] has put the unit beside each length and angle.
//!
//! - A list of objects is a table, names first. If it is wider than the terminal, each entry is a block.
//! - In a table an ID stands only where nothing else names the entry, and then in a short form, or if the
//!   person asks for IDs. In a single answer an ID is whole, since the next command takes it.
//! - A digest is shown by its first digits, and what is empty is left out.
//!
//! In a pipe and with `--json` none of this is used.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use fid_canon::{format_number, CValue};
use fid_surface::{Envelope, Outcome};

use crate::dispatch::{flag_of, has_flag};
use crate::output::sanitize;
use crate::tree::{CliMajor, CliTree};

/// How a person sees a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct People {
    /// Columns of the terminal.
    pub width: usize,
    /// Whether the tables have the IDs.
    pub ids: bool,
    /// What one usually does next, as it is typed.
    pub next: Option<String>,
}

/// The members that name a thing, the best first.
const NAMES: [&str; 5] = ["name", "label", "title", "key", "characteristic"];
/// Longest text in a cell of a table.
const CELL: usize = 40;
/// A result is at most as deep as the JSON reader takes.
const MAX_DEPTH: usize = 64;
const STEP: usize = 2;

type Obj = BTreeMap<String, CValue>;

/// The answer `env`, whose result is `result` in the units of the person.
pub(crate) fn answer(env: &Envelope, result: Option<&CValue>, people: &People) -> String {
    let mut out = String::new();
    match &env.outcome {
        Outcome::Committed => out.push_str("Done.\n"),
        Outcome::DryRun => out.push_str("Dry run: nothing was written. This would be written:\n"),
        Outcome::Computed => {}
        _ if env.error.is_some() => {}
        other => out.push_str(&format!("{}\n", label(other.as_str()))),
    }
    if let Some(e) = &env.error {
        out.push_str(&format!("error[{}]: {}\n", sanitize(e.code.as_str()), sanitize(&e.message)));
    }
    let hidden = Cell::new(false);
    let show = Show { people, whole: true, hidden: &hidden };
    match result {
        None | Some(CValue::Null) if env.outcome == Outcome::Computed => out.push_str("Nothing found.\n"),
        None => {}
        Some(CValue::Obj(o)) if o.is_empty() => {}
        Some(CValue::Obj(o)) => show.object(&mut out, o, 0, 0),
        Some(CValue::Arr(all)) if all.is_empty() => out.push_str("Nothing found.\n"),
        Some(CValue::Arr(all)) => show.list(&mut out, all, 0, 0),
        Some(one) => out.push_str(&format!("{}\n", show.text(one).unwrap_or_default())),
    }
    for (what, text) in [("Job", &env.job_id), ("Request", &env.request_id)] {
        if let Some(text) = text {
            out.push_str(&format!("{what}: {}\n", sanitize(text)));
        }
    }
    if let Some(hash) = &env.journal_entry_hash {
        out.push_str(&format!("Journal entry: {}\n", digest(hash).unwrap_or_else(|| sanitize(hash))));
    }
    if hidden.get() {
        out.push_str("Other commands take the ID of an entry: add --show-ids to see them.\n");
    }
    if let Some(next) = &people.next {
        out.push_str(&format!("Next: {}\n", sanitize(next)));
    }
    out
}

/// What one usually does with the thing that a command has just made, as it is typed. It follows from the
/// commands themselves: the ID in the result has a name, and another command needs a parameter of that name.
/// One that shows the thing comes first, then one of the same domain, then the one that needs the least.
pub(crate) fn next_step(tree: &CliTree, env: &Envelope) -> Option<String> {
    let (Outcome::Committed, Some(CValue::Obj(made))) = (&env.outcome, &env.result) else { return None };
    let done = env.command_id.split('@').next()?;
    let domain = done.split('.').next()?;
    let mut best: Option<(bool, bool, usize, &str, String)> = None;
    for (name, id) in made.iter().filter_map(|(k, v)| Some((k, str_of(v).filter(|s| is_id(s))?))) {
        for command in tree.domains.values().flatten().filter(|c| c.command_id != done) {
            let (Some(major), Some(verb)) = (command.default_major(), command.verb()) else { continue };
            // The value of an element is what people want to see of it, and its parameter is `id`.
            let value = name == "element" && gives_a_value(tree, major);
            let wanted = if value { "id" } else { name };
            let ends = ["remove", "delete", "void", "adopt", "verify"].iter().any(|v| verb.starts_with(v));
            let shows = ["show", "describe", "get"].iter().any(|v| verb.starts_with(v));
            // `id` can be the ID of anything, so it counts only among the commands about the same things.
            let same = command.command_id.split('.').next() == Some(domain);
            if ends || !needs(major, wanted) || (wanted == "id" && !same && !value) {
                continue;
            }
            let other = major.params.iter().filter(|p| p.required && p.name != wanted);
            if major.params.iter().any(|p| p.required && !has_flag(&p.name)) {
                continue;
            }
            let rest: String =
                other.clone().map(|p| format!(" {} <{}>", flag_of(&p.name), p.name.replace('_', " "))).collect();
            let typed = format!("{} {} {id}{rest}", command.path.join(" "), flag_of(wanted));
            let rank =
                (!shows || (name == "element" && !value), !same, other.count(), command.command_id.as_str(), typed);
            if best.as_ref().is_none_or(|b| rank < *b) {
                best = Some(rank);
            }
        }
    }
    best.map(|(.., typed)| typed)
}

/// Whether the command gives the value that an ID has, by its result schema.
fn gives_a_value(tree: &CliTree, major: &CliMajor) -> bool {
    let properties = match tree.results.get(major.command_id.as_str()) {
        Some(CValue::Obj(schema)) => schema.get("properties"),
        _ => None,
    };
    needs(major, "id") && matches!(properties, Some(CValue::Obj(p)) if p.contains_key("id") && p.contains_key("value"))
}

fn needs(major: &CliMajor, name: &str) -> bool {
    major.params.iter().any(|p| p.required && p.name == name && has_flag(name))
}

struct Show<'p> {
    people: &'p People,
    /// Whether IDs are whole.
    whole: bool,
    /// Set where a table leaves out an ID that a command could take.
    hidden: &'p Cell<bool>,
}

impl Show<'_> {
    /// A value that fits in a line, or `None` for one with a shape of its own. Nothing is an empty text.
    fn text(&self, v: &CValue) -> Option<String> {
        Some(match v {
            CValue::Null => String::new(),
            CValue::Bool(true) => "yes".to_string(),
            CValue::Bool(false) => "no".to_string(),
            CValue::Num(x) => format_number(*x).ok()?,
            CValue::I64(x) => x.to_string(),
            CValue::U64(x) => x.to_string(),
            CValue::F64Bits(x) => format_number(*x).ok()?,
            CValue::Str(s) if !self.whole && is_id(s) => short(s),
            CValue::Str(s) => digest(s).unwrap_or_else(|| sanitize(s)),
            CValue::Obj(o) => return self.text(written(o)?),
            CValue::Arr(all) if all.is_empty() => "none".to_string(),
            CValue::Arr(all) => {
                let each: Option<Vec<String>> = all.iter().map(|v| (!is_list(v)).then(|| self.text(v))?).collect();
                each?.join(", ")
            }
        })
    }

    fn object(&self, out: &mut String, o: &Obj, indent: usize, depth: usize) {
        let pad = " ".repeat(indent);
        if depth > MAX_DEPTH {
            return;
        }
        // Texts of several lines and what has a shape of its own come after the short facts.
        let (short, long): (Vec<_>, Vec<_>) = in_order(o.keys())
            .into_iter()
            .filter_map(|k| Some((k, o.get(k)?)))
            .partition(|(_, v)| self.text(v).is_some() && !matches!(v, CValue::Str(s) if s.trim_end().contains('\n')));
        let short: Vec<(String, String)> =
            short.into_iter().map(|(k, v)| (label(k), self.text(v).unwrap_or_default())).collect();
        for (key, text) in short.iter().filter(|(_, text)| !text.is_empty()) {
            out.push_str(&format!("{pad}{key}: {text}\n"));
        }
        for (key, v) in long {
            match v {
                CValue::Str(lines) => {
                    out.push_str(&format!("{pad}{}:\n", label(key)));
                    lines.trim_end().split('\n').for_each(|l| {
                        out.push_str(&format!("{pad}  {}\n", sanitize(l.trim_end_matches('\r'))));
                    });
                }
                CValue::Arr(all) => {
                    out.push_str(&format!("{pad}{} ({}):\n", label(key), all.len()));
                    self.list(out, all, indent + STEP, depth + 1);
                }
                CValue::Obj(inner) => {
                    out.push_str(&format!("{pad}{}:\n", label(key)));
                    self.object(out, inner, indent + STEP, depth + 1);
                }
                _ => {}
            }
        }
    }

    /// A list whose entries do not fit in a line together.
    fn list(&self, out: &mut String, all: &[CValue], indent: usize, depth: usize) {
        let pad = " ".repeat(indent);
        let rows: Option<Vec<&Obj>> =
            all.iter().map(|v| if let CValue::Obj(o) = v { written(o).is_none().then_some(o) } else { None }).collect();
        if let Some(rows) = rows {
            return self.table(out, &rows, indent, depth);
        }
        for v in all {
            match self.text(v) {
                Some(text) => out.push_str(&format!("{pad}{text}\n")),
                None => {
                    if let CValue::Obj(o) = v {
                        self.object(out, o, indent, depth + 1);
                    } else if let CValue::Arr(inner) = v {
                        out.push_str(&format!("{pad}-\n"));
                        if depth < MAX_DEPTH {
                            self.list(out, inner, indent + STEP, depth + 1);
                        }
                    }
                }
            }
        }
    }

    fn table(&self, out: &mut String, rows: &[&Obj], indent: usize, depth: usize) {
        let pad = " ".repeat(indent);
        let cells = Show { people: self.people, whole: self.people.ids, hidden: self.hidden };
        let keys: BTreeSet<&String> = rows.iter().flat_map(|r| r.keys()).collect();
        let keys = in_order(keys.into_iter());
        let of = |key: &str| -> Vec<&CValue> { rows.iter().filter_map(|r| r.get(key)).collect() };
        // An ID or a digest says nothing to a person. If they are all that there is, one of them has to do.
        let silent = |key: &str| {
            let there: Vec<&str> = of(key).into_iter().filter(|v| **v != CValue::Null).filter_map(str_of).collect();
            !there.is_empty() && there.iter().all(|s| is_id(s) || digest(s).is_some())
        };
        let named = keys.iter().any(|k| !silent(k) && of(k).iter().any(|v| str_of(v).is_some_and(|s| !s.is_empty())));
        let mut kept: Vec<&str> = keys
            .iter()
            .copied()
            .filter(|k| {
                let ids = self.people.ids && of(k).iter().any(|v| str_of(v).is_some_and(is_id));
                !silent(k) || ids || !named
            })
            .collect();
        // Two entries of one name: only the ID tells which is which, so these have it whole.
        let names: Vec<Option<String>> = match kept.first().filter(|k| NAMES.contains(*k)) {
            Some(key) => rows.iter().map(|r| r.get(*key).and_then(|v| cells.text(v))).collect(),
            None => vec![],
        };
        let twice = |i: usize| {
            let name = names.get(i).and_then(Option::as_ref);
            name.is_some_and(|name| names.iter().flatten().filter(|other| *other == name).count() > 1)
        };
        let id = keys.iter().copied().find(|k| *k == "id").or_else(|| keys.iter().copied().find(|k| silent(k)));
        let id = id.filter(|k| !kept.contains(k) && of(k).iter().any(|v| str_of(v).is_some_and(is_id)));
        let told: Vec<Obj>;
        let mut rows = rows;
        let with: Vec<&Obj>;
        if let Some(id) = id.filter(|_| (0..rows.len()).any(twice)) {
            told = (0..rows.len())
                .zip(rows)
                .map(|(i, r)| {
                    r.iter().filter(|(k, _)| *k != id || twice(i)).map(|(k, v)| (k.clone(), v.clone())).collect()
                })
                .collect();
            with = told.iter().collect();
            rows = &with;
            kept.insert(1, id);
        }
        let whole = Show { people: self.people, whole: true, hidden: self.hidden };
        let cell = |key: &str, v: &CValue| if Some(key) == id { whole.cell(v) } else { cells.cell(v) };
        if !self.people.ids && keys.iter().any(|k| of(k).iter().any(|v| str_of(v).is_some_and(is_id))) {
            self.hidden.set(true);
        }
        // A text in several lines, or a list of its own, does not fit in a cell.
        let nested = rows.iter().any(|r| kept.iter().any(|k| r.get(*k).is_some_and(|v| cell(k, v).is_none())));
        let mut columns: Vec<(String, Vec<String>)> = kept
            .iter()
            .map(|k| (label(k), rows.iter().map(|r| r.get(*k).and_then(|v| cell(k, v)).unwrap_or_default()).collect()))
            .filter(|(_, texts): &(String, Vec<String>)| texts.iter().any(|t| !t.is_empty()))
            .collect();
        // Too wide: what is the same for all is said once, below.
        let most = |(head, texts): &(String, Vec<String>)| texts.iter().chain([head]).map(|t| wide(t)).max();
        let width: usize = columns.iter().map(|c| most(c).unwrap_or(0) + 2).sum();
        let mut same = Vec::new();
        if !nested && rows.len() > 1 && indent + width > self.people.width + 2 {
            (same, columns) =
                columns.into_iter().partition(|(_, texts)| texts.iter().all(|t| Some(t) == texts.first()));
        }
        let widths: Vec<usize> = columns
            .iter()
            .map(|(head, texts)| texts.iter().chain([head]).map(|t| wide(t)).max().unwrap_or(0))
            .collect();
        let total = indent + widths.iter().map(|w| w + 2).sum::<usize>();
        if !nested && total <= self.people.width + 2 {
            let mut line = |texts: Vec<&str>| {
                let row: String =
                    texts.iter().zip(&widths).map(|(t, w)| format!("{t}{}", " ".repeat(w + 2 - wide(t)))).collect();
                out.push_str(&format!("{pad}{}\n", row.trim_end()));
            };
            line(columns.iter().map(|(head, _)| head.as_str()).collect());
            (0..rows.len())
                .for_each(|i| line(columns.iter().filter_map(|(_, t)| t.get(i)).map(String::as_str).collect()));
            let same: Vec<String> =
                same.iter().filter_map(|(head, texts)| Some(format!("{head} {}", texts.first()?))).collect();
            if !same.is_empty() {
                out.push_str(&format!("{pad}The same for all: {}\n", same.join(", ")));
            }
            return;
        }
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            let row: Obj = kept.iter().filter_map(|k| Some(((*k).to_string(), (*row.get(*k)?).clone()))).collect();
            // Any ID that is left in a block tells it from another one.
            if id.is_some() { &whole } else { &cells }.object(out, &row, indent, depth + 1);
        }
    }

    /// The text in a cell of a table; `None` if the value needs more than that.
    fn cell(&self, v: &CValue) -> Option<String> {
        let text = match v {
            CValue::Arr(all) if all.is_empty() => String::new(),
            CValue::Arr(all) if self.text(v).is_none() => match all.len() {
                1 => "1 entry".to_string(),
                n => format!("{n} entries"),
            },
            CValue::Obj(o) if written(o).is_none() => {
                let facts: Option<Vec<String>> =
                    o.iter().map(|(k, v)| Some(format!("{}: {}", k.replace('_', " "), self.text(v)?))).collect();
                sanitize(&facts?.join(", "))
            }
            _ => self.text(v)?,
        };
        let lines = matches!(v, CValue::Str(s) if s.trim_end().contains('\n'));
        (!lines && wide(&text) <= CELL).then_some(text)
    }
}

fn str_of(v: &CValue) -> Option<&str> {
    match v {
        CValue::Str(s) => Some(s),
        CValue::Obj(o) => str_of(written(o)?),
        _ => None,
    }
}

fn is_list(v: &CValue) -> bool {
    matches!(v, CValue::Arr(_))
}

/// What somebody wrote, in the object that says so: `{"text": ..., "untrusted": true}`.
fn written(o: &Obj) -> Option<&CValue> {
    let one = o.iter().find(|(k, _)| *k != "untrusted")?;
    let marked = o.len() == 2 && o.get("untrusted") == Some(&CValue::Bool(true));
    (marked && !matches!(one.1, CValue::Obj(_))).then_some(one.1)
}

/// The keys with the names first and the others as they are.
fn in_order<'k>(keys: impl Iterator<Item = &'k String>) -> Vec<&'k str> {
    let mut all: Vec<&str> = keys.map(String::as_str).collect();
    all.sort_by_key(|k| NAMES.iter().position(|n| n == k).unwrap_or(NAMES.len()));
    all
}

/// `no_hits` as `No hits`, `ai_mode` as `AI mode`.
fn label(key: &str) -> String {
    const LETTERS: [&str; 9] = ["ai", "cad", "gpu", "id", "mcp", "rms", "si", "uri", "utc"];
    let word = |(i, word): (usize, &str)| {
        if LETTERS.contains(&word) {
            return word.to_uppercase();
        }
        let mut chars = word.chars();
        match chars.next() {
            Some(first) if i == 0 => first.to_uppercase().chain(chars).collect(),
            _ => word.to_string(),
        }
    };
    sanitize(key).split('_').enumerate().map(word).collect::<Vec<_>>().join(" ")
}

pub(crate) fn is_id(s: &str) -> bool {
    s.len() == 36
        && s.bytes()
            .enumerate()
            .all(|(i, b)| if [8, 13, 18, 23].contains(&i) { b == b'-' } else { b.is_ascii_hexdigit() })
}

/// The end of an ID: the beginning is the time, and the same for all that is made together.
fn short(id: &str) -> String {
    format!("…{}", id.get(28..).unwrap_or(id))
}

/// The first digits of a digest, which are enough to compare two by eye.
fn digest(s: &str) -> Option<String> {
    let hex = s.strip_prefix("sha256:").filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
    Some(format!("sha256:{}…", hex.get(..12)?))
}

/// Columns of the terminal that `text` takes, about: East Asian characters take two.
fn wide(text: &str) -> usize {
    text.chars().map(|c| if matches!(c, '\u{1100}'..='\u{115f}' | '\u{2e80}'..='\u{a4cf}' | '\u{ac00}'..='\u{d7a3}' | '\u{f900}'..='\u{faff}' | '\u{fe30}'..='\u{fe6f}' | '\u{ff00}'..='\u{ff60}' | '\u{1f300}'..='\u{1faff}') { 2 } else { 1 }).sum()
}
