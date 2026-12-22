//! A result as a person reads it at a terminal (REQ-AUTO.CLI.OUT-008 to -015): lines of "what: value" and
//! tables, for any command alike. Nothing here knows a command: what is shown follows from the shape of the
//! result, after [`crate::units::readable`] has put the unit beside each length and angle.
//!
//! - A list of objects is a table, names first. If it is wider than the terminal, each entry is a block.
//! - What does not fit in a cell is shown below the table and is never left out.
//! - A table leaves out IDs and digests, and says so, unless nothing else names the entries. Wherever an ID
//!   or a digest is shown it is whole, because other commands take it.
//! - A text from outside cannot look like a line, a column or a value of the program.
//!
//! In a pipe and with `--json` none of this is used.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use fid_canon::{format_number, CValue};
use fid_surface::{Envelope, Outcome};
use fid_types::SideEffect;

use crate::dispatch::{flag_of, has_flag};
use crate::output::sanitize;
use crate::tree::{CliMajor, CliTree};

/// How a person sees a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct People {
    /// Columns of the terminal.
    pub width: usize,
    /// Whether the tables have the IDs and digests.
    pub ids: bool,
    /// What one usually does next, as it is typed.
    pub next: Option<String>,
    /// The flag that takes the member `next` of a result, if the command gives its list in pages.
    pub more: Option<String>,
}

/// The members that name a thing, the best first.
const NAMES: [&str; 5] = ["name", "label", "title", "key", "characteristic"];
/// Longest text in a cell of a table.
const CELL: usize = 40;
/// A result is at most as deep as the JSON reader takes.
const MAX_DEPTH: usize = 64;
const STEP: usize = 2;
/// Most names in the heading of what is shown below a table.
const MOST_NAMES: usize = 5;

type Obj = BTreeMap<String, CValue>;

/// The answer `env`, whose result is `result` in the units of the person.
pub(crate) fn answer(env: &Envelope, result: Option<&CValue>, people: &People) -> String {
    let mut out = String::new();
    let member = |key: &str| if let Some(CValue::Obj(o)) = result { o.get(key) } else { None };
    // Some commands take the dry run as a parameter and answer as if it were done.
    let tried = env.outcome == Outcome::DryRun || member("dry_run") == Some(&CValue::Bool(true));
    match &env.outcome {
        _ if env.error.is_some() => {}
        Outcome::Committed | Outcome::Computed | Outcome::DryRun if tried => {
            out.push_str("Dry run: nothing was written.\n");
            if matches!(member("events"), Some(CValue::Arr(events)) if events.is_empty()) {
                out.push_str("This command does not say what it would write.\n");
            }
        }
        Outcome::Committed => out.push_str("Done.\n"),
        Outcome::Computed => {}
        other => out.push_str(&format!("{}\n", label(other.as_str()))),
    }
    if let Some(e) = &env.error {
        out.push_str(&format!("error[{}]: {}\n", sanitize(e.code.as_str()), sanitize(&e.message)));
    }
    let (hidden, bare) = (Cell::new(false), Cell::new(false));
    let show = Show { people, hidden: &hidden, bare: &bare };
    let mut more = None;
    match result {
        None | Some(CValue::Null) if env.outcome == Outcome::Computed => out.push_str("Nothing found.\n"),
        None => {}
        Some(CValue::Obj(o)) => {
            let mut o = o.clone();
            if people.more.is_some() {
                more = o.remove("next").and_then(|token| Some(str_of(&token)?.to_string()));
            }
            if tried && matches!(o.get("events"), Some(CValue::Arr(events)) if events.is_empty()) {
                o.remove("events");
            }
            show.object(&mut out, &o, 0, 0);
            if out.is_empty() {
                out.push_str("There is nothing to show.\n");
            }
        }
        Some(CValue::Arr(all)) if all.is_empty() => out.push_str("Nothing found.\n"),
        Some(CValue::Arr(all)) => show.list(&mut out, all, 0, 0),
        Some(one) => out.push_str(&format!("{}\n", show.text(one).unwrap_or_default())),
    }
    for (what, text) in [("Job", &env.job_id), ("Request", &env.request_id), ("Journal entry", &env.journal_entry_hash)]
    {
        if let Some(text) = text {
            out.push_str(&format!("{what}: {}\n", sanitize(text)));
        }
    }
    if bare.get() {
        out.push_str("A number without a unit is as it is stored: a length in metres, an angle in radians.\n");
    }
    if hidden.get() {
        out.push_str("Other commands take the ID or the digest of an entry: add --show-ids to see them.\n");
    }
    if let (Some(flag), Some(token)) = (&people.more, more) {
        out.push_str(&format!("There is more. The next page: the same command with {flag} {}\n", sanitize(&token)));
    }
    if let Some(next) = &people.next {
        out.push_str(&format!("Next: {}\n", sanitize(next)));
    }
    out
}

/// The flag with which the command takes the token of its next page.
pub(crate) fn page_flag(tree: &CliTree, id: &str) -> Option<String> {
    let major = tree.domains.values().flatten().flat_map(|c| &c.majors).find(|m| m.command_id.as_str() == id)?;
    major.params.iter().find(|p| p.name == "page_token" && has_flag(&p.name)).map(|p| flag_of(&p.name))
}

/// The IDs in the parameters of a call: what is given is not what is made.
pub(crate) fn given(params: &CValue) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut open = vec![params];
    while let Some(v) = open.pop() {
        match v {
            CValue::Str(s) if is_id(s) => {
                found.insert(s.clone());
            }
            CValue::Arr(all) => open.extend(all),
            CValue::Obj(o) => open.extend(o.values()),
            _ => {}
        }
    }
    found
}

/// What one usually does with the thing that a command has just made, as it is typed. It follows from the
/// commands themselves: the ID in the result has a name, and another command needs a parameter of that name.
/// One that shows the thing comes first, then the one that needs the least; `project` is what was typed.
/// Nothing is proposed after a command that takes something away, for an ID that was `given`, or if a person
/// would have to confirm the next command.
pub(crate) fn next_step(
    tree: &CliTree,
    env: &Envelope,
    given: &BTreeSet<String>,
    project: Option<&str>,
) -> Option<String> {
    const TAKES_AWAY: [&str; 10] =
        ["remove", "delete", "void", "unregister", "withdraw", "reject", "deprecate", "reset", "supersede", "cancel"];
    // These say where the thing is, and not what it is.
    const PLACES: [&str; 6] = ["parent", "from", "to", "source", "target", "namespace"];
    let (Outcome::Committed, Some(CValue::Obj(made))) = (&env.outcome, &env.result) else { return None };
    let done = env.command_id.split('@').next()?;
    let (domain, verb) = done.split_once('.')?;
    let starts = |verb: &str, all: &[&str]| all.iter().any(|v| verb.split(['-', '_']).next() == Some(*v));
    if starts(verb, &TAKES_AWAY) || made.get("dry_run") == Some(&CValue::Bool(true)) {
        return None;
    }
    let ids = made.iter().filter_map(|(k, v)| Some((k.as_str(), str_of(v).filter(|s| is_id(s))?)));
    let mut best: Option<(bool, bool, bool, usize, &str, String)> = None;
    for (name, id) in ids.filter(|(name, id)| !PLACES.contains(name) && !given.contains(*id)) {
        let thing = name.strip_suffix("_id").unwrap_or(name);
        for command in tree.domains.values().flatten().filter(|c| c.command_id != done) {
            let (Some(major), Some(verb)) = (command.default_major(), command.verb()) else { continue };
            let same = command.command_id.split('.').next() == Some(domain);
            let shows = starts(verb, &["show", "describe", "get"]);
            // The value of an element is what people want to see of it. Otherwise a parameter `id` is that of
            // the thing that the command has in its name.
            let value = thing == "element" && gives_a_value(tree, major);
            let named = same && shows && verb.split_once('-').is_some_and(|(_, what)| what == thing);
            let wanted = if value || named && needs(major, "id") { "id" } else { thing };
            let unasked =
                matches!(major.side_effect, SideEffect::R0 | SideEffect::R1 | SideEffect::W1 | SideEffect::W2);
            let fits = value || same && !(thing == "element" && !shows);
            if !fits || !unasked || major.human_only || starts(verb, &TAKES_AWAY) || !needs(major, wanted) {
                continue;
            }
            if major.params.iter().any(|p| p.required && !has_flag(&p.name)) {
                continue;
            }
            let other = major.params.iter().filter(|p| p.required && p.name != wanted);
            let rest: String =
                other.clone().map(|p| format!(" {} <{}>", flag_of(&p.name), p.name.replace('_', " "))).collect();
            let project = project.map(|p| format!(" --project {p}")).unwrap_or_default();
            let typed = format!("{}{project} {} {id}{rest}", command.path.join(" "), flag_of(wanted));
            let rank = (!value, !named, !shows, other.count(), command.command_id.as_str(), typed);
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

#[derive(Clone, Copy)]
struct Show<'p> {
    people: &'p People,
    /// Set where a table leaves out an ID or a digest that a command could take.
    hidden: &'p Cell<bool>,
    /// Set where a number is shown that can be a length without a unit.
    bare: &'p Cell<bool>,
}

impl Show<'_> {
    fn number(&self, x: f64) -> Option<String> {
        self.bare.set(self.bare.get() || x.fract() != 0.0);
        format_number(x).ok()
    }

    /// A value that fits in a line, or `None` for one with a shape of its own. Nothing is an empty text.
    fn text(&self, v: &CValue) -> Option<String> {
        Some(match v {
            CValue::Null => String::new(),
            CValue::Bool(true) => "yes".to_string(),
            CValue::Bool(false) => "no".to_string(),
            CValue::Num(x) | CValue::F64Bits(x) => self.number(*x)?,
            CValue::I64(x) => x.to_string(),
            CValue::U64(x) => x.to_string(),
            CValue::Str(s) if lines(s) => return None,
            CValue::Str(s) => match bits(s) {
                Some(x) => self.number(x)?,
                None => word(s),
            },
            CValue::Obj(o) => return self.text(written(o)?),
            CValue::Arr(all) if all.is_empty() => "none".to_string(),
            CValue::Arr(all) => {
                let each: Option<Vec<String>> =
                    all.iter().map(|v| (!matches!(v, CValue::Arr(_))).then(|| self.text(v))?).collect();
                each?.join(", ")
            }
        })
    }

    fn object(&self, out: &mut String, o: &Obj, indent: usize, depth: usize) {
        let pad = " ".repeat(indent);
        if depth > MAX_DEPTH {
            return;
        }
        // What has a shape of its own comes after the short facts.
        let (short, long): (Vec<_>, Vec<_>) = in_order(o.keys())
            .into_iter()
            .filter_map(|k| Some((k, o.get(k)?)))
            .map(|(k, v)| (k, v, self.text(v)))
            .partition(|(.., text)| text.is_some());
        for (key, _, text) in short {
            let text = text.unwrap_or_default();
            if !text.is_empty() {
                out.push_str(&format!("{pad}{}: {text}\n", label(key)));
            }
        }
        for (key, v, _) in long {
            self.below(out, &label(key), v, indent, depth);
        }
    }

    /// A value with a shape of its own under its heading.
    fn below(&self, out: &mut String, heading: &str, v: &CValue, indent: usize, depth: usize) {
        let pad = " ".repeat(indent);
        match v {
            CValue::Arr(all) => {
                out.push_str(&format!("{pad}{heading} ({}):\n", all.len()));
                self.list(out, all, indent + STEP, depth + 1);
            }
            CValue::Obj(o) if written(o).is_none() => {
                let mut inner = String::new();
                self.object(&mut inner, o, indent + STEP, depth + 1);
                if inner.is_empty() {
                    out.push_str(&format!("{pad}{heading}: none\n"));
                } else {
                    out.push_str(&format!("{pad}{heading}:\n{inner}"));
                }
            }
            // A text of several lines. The mark before each says that it is one.
            v => {
                out.push_str(&format!("{pad}{heading}:\n"));
                for line in str_of(v).unwrap_or_default().trim_end().split('\n') {
                    out.push_str(format!("{pad}  | {}", sanitize(line.trim_end_matches('\r'))).trim_end());
                    out.push('\n');
                }
            }
        }
    }

    /// A list whose entries do not fit in a line together.
    fn list(&self, out: &mut String, all: &[CValue], indent: usize, depth: usize) {
        let pad = " ".repeat(indent);
        if depth > MAX_DEPTH {
            return;
        }
        let rows: Option<Vec<&Obj>> =
            all.iter().map(|v| if let CValue::Obj(o) = v { written(o).is_none().then_some(o) } else { None }).collect();
        if let Some(rows) = rows {
            return self.table(out, &rows, indent, depth);
        }
        for (i, v) in all.iter().enumerate() {
            match self.text(v) {
                Some(text) => out.push_str(&format!("{pad}{text}\n")),
                None => self.below(out, &format!("Entry {}", i + 1), v, indent, depth),
            }
        }
    }

    fn table(&self, out: &mut String, rows: &[&Obj], indent: usize, depth: usize) {
        let pad = " ".repeat(indent);
        let keys: BTreeSet<&String> = rows.iter().flat_map(|r| r.keys()).collect();
        let keys = in_order(keys.into_iter());
        let of = |key: &str| -> Vec<&CValue> { rows.iter().filter_map(|r| r.get(key)).collect() };
        // IDs and digests say nothing to a person.
        let silent = |key: &str| {
            let there: Vec<&str> = of(key).into_iter().filter(|v| **v != CValue::Null).filter_map(str_of).collect();
            !NAMES.contains(&key) && !there.is_empty() && there.iter().all(|s| is_id(s) || is_digest(s))
        };
        let names: Vec<Option<&str>> = match keys.first().filter(|k| NAMES.contains(*k)) {
            Some(key) => rows.iter().map(|r| r.get(*key).and_then(str_of).filter(|s| !s.is_empty())).collect(),
            None => vec![None; rows.len()],
        };
        // Without a name, or with one that another entry has too, only the ID tells which is which.
        let unnamed = |i: usize| {
            let name = names.get(i).copied().flatten();
            name.is_none_or(|name| names.iter().flatten().filter(|other| **other == name).count() > 1)
        };
        let id = keys.iter().copied().find(|k| *k == "id" && silent(k));
        let id = id
            .or_else(|| keys.iter().copied().find(|k| silent(k) && of(k).iter().any(|v| str_of(v).is_some_and(is_id))));
        let id = id.or_else(|| keys.iter().copied().find(|k| silent(k)));
        let id = id.filter(|_| !self.people.ids && (0..rows.len()).any(unnamed));
        let mut kept: Vec<&str> =
            keys.iter().copied().filter(|k| self.people.ids || !silent(k) || Some(*k) == id).collect();
        // Behind the name.
        if let Some(at) = id.and_then(|id| kept.iter().position(|k| *k == id)) {
            let id = kept.remove(at);
            kept.insert(kept.iter().take_while(|k| NAMES.contains(*k)).count().min(1), id);
        }
        if kept.len() < keys.len() || id.is_some() && !(0..rows.len()).all(unnamed) {
            self.hidden.set(true);
        }
        let value =
            |i: usize, key: &str| rows.get(i).and_then(|r| r.get(key)).filter(|_| Some(key) != id || unnamed(i));
        // What does not fit in a cell stands below the table, once for all that have the same.
        let mut rest: Vec<(&str, &CValue, Vec<usize>)> = vec![];
        let mut columns: Vec<(String, Vec<String>)> = vec![];
        for key in &kept {
            let mut texts = Vec::with_capacity(rows.len());
            for i in 0..rows.len() {
                let Some(v) = value(i, key) else {
                    texts.push(String::new());
                    continue;
                };
                texts.push(self.cell(v).unwrap_or_else(|| {
                    match rest.iter_mut().find(|(k, other, _)| k == key && *other == v) {
                        Some((.., all)) => all.push(i),
                        None => rest.push((key, v, vec![i])),
                    }
                    "below".to_string()
                }));
            }
            columns.push((label(key), texts));
        }
        columns.retain(|(_, texts)| texts.iter().any(|t| !t.is_empty()));
        let width = |columns: &[(String, Vec<String>)]| -> usize {
            let most = |(head, texts): &(String, Vec<String>)| texts.iter().chain([head]).map(|t| wide(t)).max();
            indent + columns.iter().map(|c| most(c).unwrap_or(0) + 2).sum::<usize>()
        };
        // Too wide: what is the same for all is said once, below.
        let most = self.people.width + 2;
        let mut same = Vec::new();
        if rows.len() > 1 && width(&columns) > most {
            let first = columns.first().map(|(head, _)| head.clone());
            (same, columns) = columns.into_iter().partition(|(head, texts)| {
                Some(head) != first.as_ref() && texts.iter().all(|t| Some(t) == texts.first() && t != "below")
            });
        }
        // Few things below a table are easier to read than many blocks, and many are not.
        if width(&columns) <= most && (rest.len() <= 1 || rest.len() * 2 <= rows.len()) {
            let widths: Vec<usize> = columns
                .iter()
                .map(|(head, texts)| texts.iter().chain([head]).map(|t| wide(t)).max().unwrap_or(0))
                .collect();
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
            for (key, v, of) in rest {
                let mut who: Vec<String> = of
                    .iter()
                    .take(MOST_NAMES)
                    .map(|i| names.get(*i).copied().flatten().map_or_else(|| format!("entry {}", i + 1), word))
                    .collect();
                if of.len() > MOST_NAMES {
                    who.push(format!("{} more", of.len() - MOST_NAMES));
                }
                self.below(out, &format!("{} of {}", label(key), who.join(", ")), v, indent, depth);
            }
            return;
        }
        for i in 0..rows.len() {
            if i > 0 {
                out.push('\n');
            }
            let row: Obj = kept.iter().filter_map(|k| Some(((*k).to_string(), value(i, k)?.clone()))).collect();
            self.object(out, &row, indent, depth + 1);
        }
    }

    /// The text in a cell of a table; `None` if the value needs more than that.
    fn cell(&self, v: &CValue) -> Option<String> {
        let whole = str_of(v).is_some_and(|s| is_id(s) || is_digest(s));
        let text = match v {
            CValue::Arr(all) if all.is_empty() => String::new(),
            CValue::Obj(o) if written(o).is_none() => {
                let facts: Option<Vec<(String, String)>> =
                    o.iter().map(|(k, v)| Some((sanitize(k).replace('_', " "), self.text(v)?))).collect();
                let facts: Vec<String> = facts?
                    .into_iter()
                    .filter(|(_, text)| !text.is_empty())
                    .map(|(k, text)| format!("{k}: {text}"))
                    .collect();
                facts.join(", ")
            }
            _ => self.text(v)?,
        };
        (whole || wide(&text) <= CELL).then_some(text)
    }
}

fn str_of(v: &CValue) -> Option<&str> {
    match v {
        CValue::Str(s) => Some(s),
        CValue::Obj(o) => str_of(written(o)?),
        _ => None,
    }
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

/// A text without anything that does not show. One with several blanks together, or at an end, stands in
/// quotation marks, because blanks part the columns.
fn word(s: &str) -> String {
    let text = sanitize(s);
    if text.contains("  ") || text.starts_with(' ') || text.ends_with(' ') {
        return format!("\"{text}\"");
    }
    text
}

fn lines(s: &str) -> bool {
    s.trim_end().contains('\n')
}

/// The number whose bits `s` is, `0x` and 16 hexadecimal digits.
fn bits(s: &str) -> Option<f64> {
    let hex = s.strip_prefix("0x").filter(|h| h.len() == 16)?;
    u64::from_str_radix(hex, 16).ok().map(f64::from_bits).filter(|x| x.is_finite())
}

/// `no_hits` as `No hits`, `ai_mode` as `AI mode`.
fn label(key: &str) -> String {
    const LETTERS: [&str; 9] = ["ai", "cad", "gpu", "id", "mcp", "rms", "si", "uri", "utc"];
    let one = |(i, part): (usize, &str)| {
        if LETTERS.contains(&part) {
            return part.to_uppercase();
        }
        let mut chars = part.chars();
        match chars.next() {
            Some(first) if i == 0 => first.to_uppercase().chain(chars).collect(),
            _ => part.to_string(),
        }
    };
    word(&sanitize(key).split('_').enumerate().map(one).collect::<Vec<_>>().join(" "))
}

fn is_id(s: &str) -> bool {
    let dash = |i| [8, 13, 18, 23].contains(&i);
    s.len() == 36 && s.bytes().enumerate().all(|(i, b)| if dash(i) { b == b'-' } else { b.is_ascii_hexdigit() })
}

fn is_digest(s: &str) -> bool {
    s.strip_prefix("sha256:").is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Columns of the terminal that `text` takes, about: East Asian characters take two.
fn wide(text: &str) -> usize {
    let two = |c| {
        matches!(c, '\u{1100}'..='\u{115f}' | '\u{2e80}'..='\u{a4cf}' | '\u{ac00}'..='\u{d7a3}'
            | '\u{f900}'..='\u{faff}' | '\u{fe30}'..='\u{fe6f}' | '\u{ff00}'..='\u{ff60}' | '\u{1f300}'..='\u{1faff}')
    };
    text.chars().map(|c| if two(c) { 2 } else { 1 }).sum()
}
