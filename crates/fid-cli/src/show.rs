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
use crate::help::quoted;
use crate::output::{file_lines, notices, printed_only, printout, report_lines, sanitize};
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
    /// The parameters of the command that have a flag, for its next page.
    pub takes: BTreeSet<String>,
    /// Whether the parameters of the call made it a dry run.
    pub tried: bool,
}

/// The members that name a thing, the best first.
const NAMES: [&str; 5] = ["name", "label", "title", "key", "characteristic"];
/// Longest text in a cell of a table.
const CELL: usize = 40;
/// Longest name in a table; a longer one stands below, and the entry has its ID.
const NAME: usize = 80;
/// Longest text in a heading.
const HEADING: usize = 30;
/// A result is at most as deep as the JSON reader takes.
const MAX_DEPTH: usize = fid_canon::MAX_DEPTH;
/// A value that is there and is nothing.
const NOTHING: &str = "-";
/// Stands for what a cell has no room for.
const BELOW: &str = "(see below)";
const STEP: usize = 2;
/// These say where a thing is or what it was made from, and not what it is.
const PLACES: [&str; 7] = ["parent", "from", "to", "source", "target", "namespace", "previous"];
/// Most names in the heading of what is shown below a table.
const MOST_NAMES: usize = 5;

type Obj = BTreeMap<String, CValue>;

/// The answer `env`, whose result is `result` in the units of the person.
pub(crate) fn answer(env: &Envelope, result: Option<&CValue>, people: &People) -> String {
    if let (None, Some(CValue::Obj(o))) = (&env.error, result) {
        if let Some(lines) = printed_only(o) {
            return lines;
        }
    }
    let mut out = String::new();
    let member = |key: &str| if let Some(CValue::Obj(o)) = result { o.get(key) } else { None };
    // What the command itself made for a person to read.
    let (mut printed, mut in_report) = (String::new(), String::new());
    result.into_iter().for_each(|result| printout(result, &mut printed));
    if let Some(result) = result.filter(|_| printed.is_empty()) {
        // What an import made, with the IDs for the next command, and the files that can be imported.
        if !file_lines(result, &mut printed) {
            report_lines(result, &mut printed);
        }
        if member("report").is_some() {
            // The warnings of a comparison, whose numbers are shown as those of any result.
            in_report = std::mem::take(&mut printed);
        }
    }
    // Some commands take the dry run as a parameter and answer as if it were done.
    let tried = env.outcome == Outcome::DryRun
        || people.tried
        || member("dry_run") == Some(&CValue::Bool(true))
        || matches!(member("outcome"), Some(CValue::Str(s)) if s == "dry_run");
    match &env.outcome {
        _ if env.error.is_some() => {}
        Outcome::Committed | Outcome::Computed | Outcome::DryRun if tried => {
            out.push_str(if env.journal_entry_hash.is_none() {
                "Dry run: nothing was written.\n"
            } else {
                "Dry run: only the call itself was written to the journal.\n"
            });
            if matches!(member("events"), Some(CValue::Arr(events)) if events.is_empty()) {
                out.push_str("This command does not say what it would write.\n");
            }
        }
        // A command that went well can report that what it ran did not.
        Outcome::Committed | Outcome::Computed if failed(result).is_some() => {
            let how = failed(result).unwrap_or_default();
            out.push_str(&format!("The command ran, but its outcome is: {}\n", sanitize(how)));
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
        None | Some(CValue::Null) => {}
        Some(_) if !printed.is_empty() => {
            out.push_str(&printed);
            if let Some(CValue::Str(how)) = member("interpretation") {
                out.push_str(&format!("Interpretation: {}\n", sanitize(how)));
            }
            out.push_str("This is a summary for reading. The whole result: the same command with --json\n");
        }
        Some(CValue::Obj(o)) if written(o).is_none() => {
            let mut o = o.clone();
            more = next_page(&mut o, &people.takes);
            if tried && matches!(o.get("events"), Some(CValue::Arr(events)) if events.is_empty()) {
                o.remove("events");
            }
            if o.is_empty() && out.is_empty() {
                out.push_str("There is nothing to show.\n");
            }
            show.object(&mut out, &o, 0, 0);
        }
        Some(CValue::Arr(all)) if all.is_empty() => out.push_str("Nothing found.\n"),
        Some(CValue::Arr(all)) => show.list(&mut out, all, 0, 0),
        Some(one) => show.member(&mut out, "Answer", one, 0, 0),
    }
    out.push_str(&in_report);
    if let Some(result) = result {
        let mut said = String::new();
        notices(result, &mut said);
        for line in said.lines() {
            let (what, text) = line.split_once(": ").unwrap_or((line, ""));
            if what != "outcome" {
                out.push_str(&format!("{}: {text}\n", label(what)));
            }
        }
    }
    for (what, text) in [("Job", &env.job_id), ("Request", &env.request_id), ("Journal entry", &env.journal_entry_hash)]
    {
        if let Some(text) = text {
            out.push_str(&format!("{what}: {}\n", sanitize(text)));
        }
    }
    if bare.get() {
        out.push_str(match env.command_id.split('.').next() {
            Some("report") => {
                "A number without a unit is as the report stores it: the size of a letter in hundredths of a point, a \
                 length on the sheet in hundredths of a millimetre.\n"
            }
            Some("settings") => "A number without a unit is in the unit that the description of the setting names.\n",
            _ => {
                "A number without a unit is as it is stored: a length is in metres and an angle in radians, unless the \
                 help of the command says otherwise.\n"
            }
        });
    }
    if hidden.get() {
        out.push_str("Other commands take the ID or the digest of an entry: add --show-ids to see them.\n");
    }
    if let Some(more) = more {
        out.push_str(&format!("There is more. The next page: the same command with {more}\n"));
    }
    if let Some(next) = &people.next {
        out.push_str(&format!("Next: {}\n", sanitize(next)));
    }
    out
}

/// How something ended that the command only ran, if it did not end well.
fn failed(result: Option<&CValue>) -> Option<&str> {
    let Some(CValue::Obj(o)) = result else { return None };
    let how = o.get("outcome").and_then(str_of)?;
    (matches!(o.get("error"), Some(CValue::Obj(_))) || ["failed", "cancelled"].contains(&how)).then_some(how)
}

/// The parameters with a flag of the command `id`.
pub(crate) fn takes(tree: &CliTree, id: &str) -> BTreeSet<String> {
    let majors = tree.domains.values().flatten().flat_map(|c| &c.majors);
    let of = majors.filter(|m| m.command_id.as_str() == id).flat_map(|m| &m.params);
    of.filter(|p| has_flag(&p.name)).map(|p| p.name.clone()).collect()
}

/// Whether the parameters say that nothing is to be written.
pub(crate) fn is_trial(params: &CValue) -> bool {
    let CValue::Obj(o) = params else { return false };
    ["dry_run", "preview"].iter().any(|k| o.get(*k) == Some(&CValue::Bool(true)))
}

/// Takes the members out of a result that say how its list goes on, and gives the flags that get the rest.
/// Which are which follows from the names: the member `next` for the place, or `next_offset` for `offset`, and
/// with it the state that the place belongs to.
fn next_page(o: &mut Obj, takes: &BTreeSet<String>) -> Option<String> {
    let place = |key: &str| match key.strip_prefix("next")? {
        "" => ["page_token", "cursor", "start", "offset"].into_iter().find(|p| takes.contains(*p)).map(str::to_string),
        rest => rest.strip_prefix('_').filter(|p| takes.contains(*p)).map(str::to_string),
    };
    let (key, param) = o.keys().find_map(|key| Some((key.clone(), place(key)?)))?;
    let typed = |v: &CValue| match v {
        CValue::Str(s) => quoted(s).filter(|t| sanitize(t) == *t),
        CValue::Num(x) => format_number(*x).ok(),
        CValue::I64(x) => Some(x.to_string()),
        CValue::U64(x) => Some(x.to_string()),
        _ => None,
    };
    if o.get(&key) == Some(&CValue::Null) {
        o.remove(&key);
        return None;
    }
    // What cannot be typed stays among the facts.
    let mut flags = format!("{} {}", flag_of(&param), typed(o.get(&key)?)?);
    for of in ["state", "digest"].into_iter().filter(|of| takes.contains(*of)) {
        if let Some(value) = o.get(of).and_then(typed) {
            flags.push_str(&format!(" {} {value}", flag_of(of)));
        }
    }
    o.remove(&key);
    Some(flags)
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
/// would have to confirm the next command. One that does not show the thing has to make something with it:
/// what else can be done with a thing is no step that usually comes next.
pub(crate) fn next_step(
    tree: &CliTree,
    env: &Envelope,
    given: &BTreeSet<String>,
    project: Option<&str>,
) -> Option<String> {
    // The first word of a verb, which has a dash behind it or stands alone.
    const TAKES_AWAY: [&str; 10] = [
        "remove-",
        "delete-",
        "void-",
        "unregister-",
        "withdraw-",
        "reject-",
        "deprecate-",
        "reset-",
        "supersede-",
        "cancel-",
    ];
    let (Outcome::Committed, Some(CValue::Obj(made))) = (&env.outcome, &env.result) else { return None };
    let done = env.command_id.split('@').next()?;
    let (domain, verb) = done.split_once('.')?;
    let starts = |verb: &str, all: &[&str]| {
        let verb = format!("{}-", verb.replace('_', "-"));
        all.iter().any(|first| verb.starts_with(first))
    };
    if failed(env.result.as_ref()).is_some()
        || starts(verb, &TAKES_AWAY)
        || made.get("dry_run") == Some(&CValue::Bool(true))
    {
        return None;
    }
    // `id` is that of the thing that the command has in its name.
    let noun = verb.split_once('_').map_or("", |(_, what)| what);
    let project = match project.map(quoted) {
        Some(Some(typed)) if sanitize(&typed) == typed => format!(" --project {typed}"),
        Some(_) => return None,
        None => String::new(),
    };
    let ids = made.iter().filter_map(|(k, v)| Some((k.as_str(), str_of(v).filter(|s| is_id(s))?)));
    let mut best: Option<(bool, bool, bool, usize, &str, String)> = None;
    for (name, id) in ids.filter(|(name, id)| !PLACES.contains(name) && !given.contains(*id)) {
        let thing = if name == "id" { noun } else { name.strip_suffix("_id").unwrap_or(name) };
        for command in tree.domains.values().flatten().filter(|c| c.command_id != done) {
            let (Some(major), Some(verb)) = (command.default_major(), command.verb()) else { continue };
            let same = command.command_id.split('.').next() == Some(domain);
            let shows = starts(verb, &["show-", "describe-", "get-"]);
            // The value of an element is what people want to see of it. Otherwise a parameter `id` is that of
            // the thing that the command has in its name.
            let value = thing == "element" && gives_a_value(tree, major);
            let named = same && shows && verb.split_once('-').is_some_and(|(_, what)| what == thing);
            let wanted = if value || named && needs(major, "id") { "id" } else { thing };
            let unasked =
                matches!(major.side_effect, SideEffect::R0 | SideEffect::R1 | SideEffect::W1 | SideEffect::W2);
            let makes = starts(verb, &["create-", "add-"]) && thing != "element";
            let fits = value || same && (shows || makes);
            if !fits || !unasked || major.human_only || starts(verb, &TAKES_AWAY) || !needs(major, wanted) {
                continue;
            }
            if major.params.iter().any(|p| p.required && !has_flag(&p.name)) {
                continue;
            }
            let other = major.params.iter().filter(|p| p.required && p.name != wanted);
            let rest: String =
                other.clone().map(|p| format!(" {} <{}>", flag_of(&p.name), p.name.replace('_', " "))).collect();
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
    /// What is deep inside does not go over the middle, or the terminal would break the lines.
    fn pad(&self, indent: usize) -> String {
        " ".repeat(indent.min(self.people.width / 2))
    }

    fn number(&self, x: f64) -> Option<String> {
        // Zero is the same in every unit.
        self.bare.set(self.bare.get() || x != 0.0);
        format_number(x).ok()
    }

    /// A value that fits in a line, or `None` for one with a shape of its own.
    fn text(&self, v: &CValue) -> Option<String> {
        Some(match v {
            CValue::Null => NOTHING.to_string(),
            CValue::Bool(true) => "yes".to_string(),
            CValue::Bool(false) => "no".to_string(),
            CValue::Num(x) | CValue::F64Bits(x) => self.number(*x)?,
            CValue::I64(x) => x.to_string(),
            CValue::U64(x) => x.to_string(),
            CValue::Str(s) if lines(s) => return None,
            CValue::Str(s) => match bits(s) {
                // It can also be a text that only looks like that.
                Some(x) => format!("{} ({})", word(s), self.number(x)?),
                None => word(s),
            },
            CValue::Obj(o) => match written(o)? {
                CValue::Str(s) => (!lines(s)).then(|| word(s))?,
                other => self.text(other)?,
            },
            CValue::Arr(all) if all.is_empty() => "none".to_string(),
            CValue::Arr(all) => {
                let each: Option<Vec<String>> =
                    all.iter().map(|v| (!matches!(v, CValue::Arr(_))).then(|| self.part(v))?).collect();
                each?.join(", ")
            }
        })
    }

    /// A value between others in a line: a text with a sign that parts them stands in quotation marks.
    fn part(&self, v: &CValue) -> Option<String> {
        let text = self.text(v)?;
        // The units put a point into such brackets, which hold it together.
        let point = matches!(v, CValue::Str(s) if s.starts_with('['));
        let parts = !point && str_of(v).is_some() && !text.starts_with('"') && text.contains([',', ':', ';', '"']);
        let whole = str_of(v).is_some_and(is_digest);
        Some(if parts && !whole { in_marks(&text) } else { text })
    }

    fn object(&self, out: &mut String, o: &Obj, indent: usize, depth: usize) {
        // What has a shape of its own comes after the short facts.
        let (short, long): (Vec<_>, Vec<_>) = in_order(o.keys())
            .into_iter()
            .filter_map(|k| Some((k, o.get(k)?)))
            .partition(|(_, v)| self.text(v).is_some());
        for (key, v) in short.into_iter().chain(long) {
            self.member(out, &label(key), v, indent, depth);
        }
    }

    /// One fact, in a line or under its heading.
    fn member(&self, out: &mut String, heading: &str, v: &CValue, indent: usize, depth: usize) {
        let pad = self.pad(indent);
        let Some(text) = self.text(v) else { return self.below(out, heading, v, indent, depth) };
        // The terminal would go on with a long text at the beginning of a line, where the program writes. An ID
        // is taken over whole.
        let whole = str_of(v).is_some_and(|s| is_id(s) || is_digest(s));
        if whole || pad.len() + wide(heading) + 2 + wide(&text) <= self.people.width {
            out.push_str(&format!("{pad}{heading}: {text}\n"));
        } else {
            out.push_str(&format!("{pad}{heading}:\n"));
            self.marked(out, &text, indent + STEP);
        }
    }

    /// A long text in lines of the width of the terminal, each with a mark that says that it is one.
    fn marked(&self, out: &mut String, text: &str, indent: usize) {
        let pad = self.pad(indent);
        let room = self.people.width.saturating_sub(pad.len() + 2).max(8);
        let mut row = String::new();
        let mut used = 0;
        for piece in text.split_inclusive(' ') {
            let w = wide(piece.trim_end_matches(' '));
            // Between words, and so between numbers; only what has no blank is broken inside.
            if used > 0 && used + w > room {
                out.push_str(format!("{pad}| {row}").trim_end());
                out.push('\n');
                row.clear();
                used = 0;
            }
            for c in piece.chars() {
                let w = wide(c.encode_utf8(&mut [0; 4]));
                if used + w > room && c != ' ' {
                    out.push_str(&format!("{pad}| {row}\n"));
                    row.clear();
                    used = 0;
                }
                row.push(c);
                used += w;
            }
        }
        out.push_str(format!("{pad}| {row}").trim_end());
        out.push('\n');
    }

    /// A value with a shape of its own under its heading.
    fn below(&self, out: &mut String, heading: &str, v: &CValue, indent: usize, depth: usize) {
        let pad = self.pad(indent);
        if depth > MAX_DEPTH {
            out.push_str(&format!("{pad}{heading}: too deep to show here; --json has it\n"));
            return;
        }
        match v {
            CValue::Arr(all) => {
                out.push_str(&format!("{pad}{heading} ({}):\n", all.len()));
                self.list(out, all, indent + STEP, depth + 1);
            }
            CValue::Obj(o) if o.is_empty() => out.push_str(&format!("{pad}{heading}: none\n")),
            CValue::Obj(o) if written(o).is_none() => {
                out.push_str(&format!("{pad}{heading}:\n"));
                self.object(out, o, indent + STEP, depth + 1);
            }
            // A text of several lines.
            v => {
                out.push_str(&format!("{pad}{heading}:\n"));
                for line in str_of(v).unwrap_or_default().trim_end().split('\n') {
                    self.marked(out, &sanitize(line.trim_end_matches('\r')), indent + STEP);
                }
            }
        }
    }

    /// A list whose entries do not fit in a line together.
    fn list(&self, out: &mut String, all: &[CValue], indent: usize, depth: usize) {
        let pad = self.pad(indent);
        let rows: Option<Vec<&Obj>> =
            all.iter().map(|v| if let CValue::Obj(o) = v { written(o).is_none().then_some(o) } else { None }).collect();
        if let Some(rows) = rows {
            return self.table(out, &rows, indent, depth);
        }
        for (i, v) in all.iter().enumerate() {
            match self.text(v) {
                Some(text) if pad.len() + wide(&text) <= self.people.width => out.push_str(&format!("{pad}{text}\n")),
                Some(text) => self.marked(out, &text, indent),
                None => self.below(out, &format!("Entry {}", i + 1), v, indent, depth),
            }
        }
    }

    fn table(&self, out: &mut String, rows: &[&Obj], indent: usize, depth: usize) {
        let pad = self.pad(indent);
        let keys: BTreeSet<&String> = rows.iter().flat_map(|r| r.keys()).collect();
        let keys = in_order(keys.into_iter());
        let of = |key: &str| -> Vec<&CValue> { rows.iter().filter_map(|r| r.get(key)).collect() };
        // IDs and digests say nothing to a person.
        let silent = |key: &str| {
            let there: Vec<&CValue> = of(key).into_iter().filter(|v| **v != CValue::Null).collect();
            let one = |v: &&CValue| str_of(v).is_some_and(|s| is_id(s) || is_digest(s));
            !NAMES.contains(&key) && !there.is_empty() && there.iter().all(one)
        };
        // As they are read: what looks the same is the same name here.
        let names: Vec<Option<String>> = match keys.first().filter(|k| NAMES.contains(*k)) {
            Some(key) => {
                let shown = |s: &str| word(s).replace(['\u{200c}', '\u{200d}'], "");
                rows.iter().map(|r| r.get(*key).and_then(str_of).filter(|s| !s.is_empty()).map(shown)).collect()
            }
            None => vec![None; rows.len()],
        };
        let mut times: BTreeMap<&str, usize> = BTreeMap::new();
        names.iter().flatten().for_each(|name| *times.entry(name).or_default() += 1);
        // Without a name, with one that another entry has too, or with one that cannot be typed as it is shown,
        // only the ID tells which is which.
        let typed = |r: &&Obj| {
            let name = keys.first().and_then(|k| r.get(*k)).and_then(str_of);
            // An ID means what has that ID, the shell takes marks away, and a dash begins a flag.
            let plain = |s: &str| sanitize(s) == s && !is_id(s) && !s.contains(['"', '\\']) && !s.starts_with('-');
            name.is_some_and(|s| plain(s) && wide(s) <= NAME)
        };
        let unnamed: Vec<bool> = names
            .iter()
            .zip(rows)
            .map(|(n, r)| !typed(r) || n.as_deref().is_none_or(|name| times.get(name).is_some_and(|n| *n > 1)))
            .collect();
        let mut ids: Vec<&str> = vec![];
        if !self.people.ids && unnamed.contains(&true) {
            // The ID is what each of them has, and has alone; not what it belongs to, if there is a choice.
            let mut all: Vec<&str> = keys.iter().copied().filter(|k| silent(k)).collect();
            all.sort_by_key(|k| (*k != "id", PLACES.contains(k)));
            let alone = |key: &&str| {
                let mut seen = BTreeSet::new();
                rows.iter()
                    .zip(&unnamed)
                    .filter(|(_, unnamed)| **unnamed)
                    .all(|(r, _)| r.get(*key).and_then(str_of).is_some_and(|s| seen.insert(s)))
            };
            ids = all.iter().copied().find(|k| alone(k)).map_or_else(|| all.clone(), |k| vec![k]);
        }
        let mut kept: Vec<&str> =
            keys.iter().copied().filter(|k| self.people.ids || !silent(k) || ids.contains(k)).collect();
        // Behind the name.
        kept.sort_by_key(|k| (!NAMES.contains(k), !ids.contains(k)));
        if kept.len() < keys.len() || !ids.is_empty() && unnamed.contains(&false) {
            self.hidden.set(true);
        }
        let value = |i: usize, key: &str| {
            let there = !ids.contains(&key) || unnamed.get(i) == Some(&true);
            rows.get(i).and_then(|r| r.get(key)).filter(|_| there)
        };
        // What does not fit in a cell stands below the table, once for all that have the same.
        let mut rest: Vec<(&str, &CValue, Vec<usize>)> = vec![];
        let mut known: BTreeMap<(&str, Vec<u8>), usize> = BTreeMap::new();
        let mut columns: Vec<(String, Vec<String>)> = vec![];
        for key in &kept {
            let mut texts = Vec::with_capacity(rows.len());
            for i in 0..rows.len() {
                let Some(v) = value(i, key) else {
                    texts.push(String::new());
                    continue;
                };
                // A name is whole, so that it can be typed.
                let name = str_of(v).filter(|s| NAMES.contains(key) && !lines(s)).map(word).filter(|n| wide(n) <= NAME);
                texts.push(name.or_else(|| self.cell(v)).unwrap_or_else(|| {
                    // What cannot be written as JSON is its own.
                    let bytes = fid_canon::to_canonical_bytes(v).unwrap_or_else(|_| format!("{i} {key}").into_bytes());
                    let at = *known.entry((key, bytes)).or_insert(rest.len());
                    match rest.get_mut(at) {
                        Some((.., all)) => all.push(i),
                        None => rest.push((key, v, vec![i])),
                    }
                    BELOW.to_string()
                }));
            }
            columns.push((label(key), texts));
        }
        // A column without anything is only named.
        let empty = |(_, texts): &(String, Vec<String>)| texts.iter().all(|t| t.is_empty() || t == NOTHING);
        let (mut none, mut some): (Vec<_>, Vec<_>) = columns.into_iter().partition(empty);
        if some.is_empty() {
            std::mem::swap(&mut none, &mut some);
        }
        let mut columns = some;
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
                Some(head) != first.as_ref() && texts.iter().all(|t| Some(t) == texts.first() && t != BELOW)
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
            if !same.is_empty() {
                out.push_str(&format!("{pad}The same for all:\n"));
                for (head, texts) in &same {
                    out.push_str(&format!("{pad}  {head}: {}\n", texts.first().map_or("", String::as_str)));
                }
            }
            for (head, _) in none {
                out.push_str(&format!("{pad}{head}: none for all\n"));
            }
            for (key, v, of) in rest {
                let mut who: Vec<String> = of
                    .iter()
                    .take(MOST_NAMES)
                    .map(|i| names.get(*i).cloned().flatten().map_or_else(|| format!("entry {}", i + 1), |n| short(&n)))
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
                let fact = |(k, v): (&String, &CValue)| match v {
                    CValue::Arr(_) => None,
                    v => Some(format!("{}: {}", label(k).to_lowercase(), self.part(v)?)),
                };
                o.iter().map(fact).collect::<Option<Vec<_>>>()?.join(", ")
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

/// A text without anything that does not show. An empty one, and one with several blanks together, with
/// other blanks than the usual or with one at an end, stands in quotation marks, because blanks part the
/// columns.
fn word(s: &str) -> String {
    let text = sanitize(s);
    let blank = |c: char| c.is_whitespace();
    let odd = text.chars().any(|c| blank(c) && c != ' ') || text.contains("  ");
    if text.is_empty() || odd || text.starts_with(blank) || text.ends_with(blank) {
        return in_marks(&text);
    }
    text
}

fn in_marks(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A name in a heading, which is no place for a long one.
fn short(name: &str) -> String {
    if is_id(name) || is_digest(name) || name.chars().count() <= HEADING {
        return name.to_string();
    }
    format!("{}…", name.chars().take(HEADING).collect::<String>())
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
    if key == "next" {
        // That word is for the command that the program proposes.
        return "Goes on at".to_string();
    }
    let key = key.trim_matches('_');
    short(&word(&sanitize(key).split('_').enumerate().map(one).collect::<Vec<_>>().join(" ")))
}

pub(crate) fn is_id(s: &str) -> bool {
    s.len() == 36
        && s.bytes()
            .enumerate()
            .all(|(i, b)| if [8, 13, 18, 23].contains(&i) { b == b'-' } else { b.is_ascii_hexdigit() })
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
