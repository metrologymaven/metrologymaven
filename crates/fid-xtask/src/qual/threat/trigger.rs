//! `cargo xtask qual threat trigger`: does a pull request change what the threat model answers for
//! (spec node `QUAL.THREAT.TRIGGER`)?
//!
//! These changes need an answer:
//!
//! - `command`: a command of a class in [`CLASSES`] that the base does not have, or has with another
//!   class;
//! - `listener`: a changed file of the product that calls one of [`APIS_FILE`] in a crate which
//!   [`LISTENERS_FILE`] does not list, or a change to one of the two lists;
//! - `boundary`: a change to [`BOUNDARIES_FILE`];
//! - `check`: a change to this check itself ([`CHECK_DIR`]).
//!
//! The answer is a change to [`REGISTER_FILE`] in the same pull request, or an open issue with the
//! label [`LABEL`] that its text links. The text and the labels are data: they are only searched for
//! the number of an issue and for that one label.
//!
//! This reminds people who mean well. The pull request brings its own lists, its own manifest of the
//! head and its own copy of this check, so it does not stop anybody who wants to get past it.
//!
//! What the changed files call is read from their present content, not from a diff. All callers that
//! are there already are in the list, so a call outside of it is new. The search for names is a
//! heuristic: a socket that a library opens is found only through the list.

use crate::ci_plan::parse_changed;
use crate::qual::evid::anom::parse_issues;
use crate::qual::input::read;
use crate::registry_gate::load_declarations;
use crate::rel::sbom::REPO;
use fid_canon::{parse_with_limits, CValue};
use fid_registry::{Manifest, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use toml::{Table, Value};

/// The label of an issue that answers a trigger.
pub const LABEL: &str = "threat-model";
pub const REGISTER_FILE: &str = "security/threat/register.toml";
pub const BOUNDARIES_FILE: &str = "security/threat/boundaries.toml";
/// The crates that open a listening socket, and why.
pub const LISTENERS_FILE: &str = "security/listeners.toml";
/// The names of the functions that open one, one in each line.
pub const APIS_FILE: &str = "security/listener-apis.txt";
/// The source of this check and of the register's.
pub const CHECK_DIR: &str = "crates/fid-xtask/src/qual/threat/";
/// The schema of [`LISTENERS_FILE`].
pub const LISTENERS_SCHEMA: &str = "qual-listeners/1";
/// Commands of these classes can move a machine, sign, release, send or administer.
pub const CLASSES: [SideEffect; 5] = [SideEffect::M1, SideEffect::S1, SideEffect::W3, SideEffect::X1, SideEffect::A0];

pub const USAGE: &str = "usage: cargo xtask qual threat trigger --base <manifest.json> --head <manifest.json> \
                         --changed <file> --event <json> --issues <json> [--root <dir>]";

/// One change that needs an answer.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Trigger {
    /// A command, `id@major`, its class and the one that it had.
    Command(String, SideEffect, Option<SideEffect>),
    /// A crate and what it calls, or the changed list.
    Listener(String),
    /// The changed file.
    Boundary(String),
    /// The changed file.
    Check(String),
}

impl fmt::Display for Trigger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Trigger::Command(c, class, None) => write!(f, "command {c}: new, class {class:?}"),
            Trigger::Command(c, class, Some(was)) => write!(f, "command {c}: class {class:?}, was {was:?}"),
            Trigger::Listener(what) => write!(f, "listener {what}"),
            Trigger::Boundary(what) => write!(f, "boundary {what}"),
            Trigger::Check(what) => write!(f, "check {what}"),
        }
    }
}

/// The commands that are new in one of [`CLASSES`] (REQ-QUAL.THREAT.TRIGGER-001).
pub fn commands(base: &Manifest, head: &Manifest) -> BTreeSet<Trigger> {
    let new = head.commands.iter().filter_map(|(key, def)| {
        let (class, before) = (def.side_effect, base.commands.get(key).map(|d| d.side_effect));
        let asks = CLASSES.contains(&class) && before != Some(class);
        asks.then(|| Trigger::Command(format!("{}@{}", key.id, key.major), class, before))
    });
    new.collect()
}

/// The crates of [`LISTENERS_FILE`]: `[[listener]]` with `crate` and `why`.
pub fn parse_listeners(bytes: &[u8]) -> Result<BTreeSet<String>, String> {
    let s = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let table: Table = s.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
    if table.get("schema").and_then(Value::as_str) != Some(LISTENERS_SCHEMA) {
        return Err(format!("schema must be {LISTENERS_SCHEMA:?}"));
    }
    let list = match table.get("listener") {
        None => return Ok(BTreeSet::new()),
        Some(Value::Array(a)) => a,
        Some(_) => return Err("listener must be a list of tables".into()),
    };
    let one = |v: &Value| {
        let name = v.get("crate").and_then(Value::as_str).filter(|s| !s.is_empty())?;
        v.get("why").and_then(Value::as_str).filter(|s| !s.trim().is_empty())?;
        Some(name.to_string())
    };
    let crates: Option<BTreeSet<String>> = list.iter().map(one).collect();
    crates.ok_or_else(|| "each listener needs `crate` and `why`".into())
}

/// The names of [`APIS_FILE`]. Empty lines and lines that start with `#` are left out.
pub fn parse_apis(bytes: &[u8]) -> Result<Vec<String>, String> {
    let s = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let names: Vec<String> =
        s.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_string).collect();
    if names.is_empty() {
        return Err("no name of a function".into());
    }
    Ok(names)
}

/// The folder of the crate of a Rust file that is part of the product: `fid-ctrl` for
/// `crates/fid-ctrl/src/server.rs`. Tests, benches and examples are no part of it.
pub fn product_crate(path: &str) -> Option<&str> {
    let mut parts = path.split('/');
    let (Some("crates" | "apps" | "vendor"), Some(name), Some(next)) = (parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let product = path.ends_with(".rs") && !matches!(next, "tests" | "benches" | "examples");
    product.then_some(name)
}

/// The names of `apis` that stand in `source` outside of lines that are only a comment.
pub fn calls<'a>(source: &str, apis: &'a [String]) -> Vec<&'a str> {
    let code = |l: &&str| !l.trim_start().starts_with("//");
    let there = |api: &&String| source.lines().filter(code).any(|l| l.contains(api.as_str()));
    apis.iter().filter(there).map(String::as_str).collect()
}

/// `text` without comments, fenced code, quotes and code in a line: a number there is no link that a
/// reader sees.
pub fn visible(text: &str) -> String {
    let (mut shown, mut rest) = (String::new(), text);
    while let Some((before, after)) = rest.split_once("<!--") {
        shown.push_str(before);
        shown.push(' ');
        rest = after.split_once("-->").map_or("", |(_, r)| r);
    }
    shown.push_str(rest);
    let mut out = String::new();
    // The character and the length of the fence that is open.
    let mut fence: Option<(char, usize)> = None;
    for line in shown.lines() {
        let l = line.trim_start();
        let first = l.chars().next().unwrap_or(' ');
        let run = l.chars().take_while(|c| *c == first).count();
        let mark = matches!(first, '`' | '~') && run >= 3;
        match fence {
            Some((c, n)) => {
                if mark && c == first && run >= n {
                    fence = None;
                }
            }
            None if mark => fence = Some((first, run)),
            None if first == '>' => {}
            None => {
                out.extend(l.split('`').step_by(2).flat_map(|part| [part, " "]));
                out.push('\n');
            }
        }
    }
    out
}

/// The numbers of the issues of this repository that `text` names, as `#42` or by address.
pub fn linked(text: &str) -> BTreeSet<u64> {
    let issues = format!("{REPO}/issues/");
    let number = |rest: &str| {
        let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        rest.get(..end).and_then(|n| n.parse().ok())
    };
    let by_number = text.match_indices('#').filter(|(i, _)| {
        // `other/repo#42` is the issue of another repository.
        let before = text.get(..*i).and_then(|s| s.chars().next_back());
        !before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '&'))
    });
    let by_address = text.match_indices(issues.as_str());
    by_number.chain(by_address).filter_map(|(i, s)| text.get(i + s.len()..).and_then(number)).collect()
}

/// The text of the pull request in the event file of the CI service.
pub fn body(event: &[u8]) -> Result<String, String> {
    let v = parse_with_limits(event, event.len(), 64).map_err(|e| e.to_string())?;
    let CValue::Obj(event) = v else { return Err("not a JSON object".into()) };
    let Some(CValue::Obj(pr)) = event.get("pull_request") else { return Err("no pull_request".into()) };
    match pr.get("body") {
        Some(CValue::Str(s)) => Ok(s.clone()),
        Some(CValue::Null) => Ok(String::new()),
        _ => Err("the pull request has no body".into()),
    }
}

/// What the check reads.
pub struct Inputs<'a> {
    pub base: &'a Path,
    pub head: &'a Path,
    pub changed: &'a Path,
    pub event: &'a Path,
    pub issues: &'a Path,
    pub root: &'a Path,
}

/// The triggers and whether they are answered. `Err`: an input cannot be read (`TRIGGER-PARSE`).
pub fn run(i: &Inputs<'_>) -> Result<(BTreeSet<Trigger>, bool), String> {
    let of = |path: &Path, m: String| format!("{}: {m}", path.display());
    let manifest = |p: &Path| load_declarations(p).map_err(|e| e.detail);
    let (base, head) = (manifest(i.base)?, manifest(i.head)?);
    for (path, m) in [(i.base, &base), (i.head, &head)] {
        if m.commands.is_empty() {
            return Err(of(path, "the manifest has no command".into()));
        }
    }
    let mut triggers = commands(&base, &head);
    let changed = parse_changed(&read(i.changed)?).map_err(|e| of(i.changed, e.to_string()))?;

    triggers.extend(changed.iter().filter_map(|file| {
        let what = format!("{file} changes");
        match file.as_str() {
            LISTENERS_FILE | APIS_FILE => Some(Trigger::Listener(what)),
            BOUNDARIES_FILE => Some(Trigger::Boundary(what)),
            f if f.starts_with(CHECK_DIR) => Some(Trigger::Check(what)),
            _ => None,
        }
    }));
    let (list, names) = (i.root.join(LISTENERS_FILE), i.root.join(APIS_FILE));
    let listed = parse_listeners(&read(&list)?).map_err(|m| of(&list, m))?;
    let apis = parse_apis(&read(&names)?).map_err(|m| of(&names, m))?;
    for path in &changed {
        let Some(name) = product_crate(path).filter(|c| !listed.contains(*c)) else { continue };
        let file = i.root.join(path);
        if !file.exists() {
            continue; // deleted; the two lists were read from the same root
        }
        let source = read(&file)?;
        let found = calls(&String::from_utf8_lossy(&source), &apis);
        triggers.extend(found.into_iter().map(|api| Trigger::Listener(format!("{name}: {path} calls {api}"))));
    }

    let links = linked(&visible(&body(&read(i.event)?).map_err(|m| of(i.event, m))?));
    let issues = parse_issues(&read(i.issues)?, LABEL).map_err(|e| e.to_string())?;
    let issue = links.iter().any(|n| issues.get(n).is_some_and(|i| i.open && i.labelled));
    Ok((triggers, issue || changed.contains(REGISTER_FILE)))
}

/// The command line after `qual threat trigger`. Exit 0: nothing to answer, or answered; 1: not
/// answered; 2: bad usage or an input that cannot be read.
pub fn cli(args: &[String]) -> ExitCode {
    let names = ["--base", "--head", "--changed", "--event", "--issues", "--root"];
    let mut given: BTreeMap<&str, PathBuf> = BTreeMap::from([("--root", PathBuf::from("."))]);
    let mut it = args.iter();
    while let Some(name) = it.next() {
        let (true, Some(v)) = (names.contains(&name.as_str()), it.next()) else {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        };
        given.insert(name, PathBuf::from(v));
    }
    let [Some(base), Some(head), Some(changed), Some(event), Some(issues), Some(root)] = names.map(|n| given.get(n))
    else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match run(&Inputs { base, head, changed, event, issues, root }) {
        Err(m) => {
            println!("TRIGGER-PARSE: {m}");
            ExitCode::from(2)
        }
        Ok((triggers, answered)) => {
            for t in &triggers {
                // A path can have characters that turn the text around.
                println!("{}", t.to_string().escape_debug());
            }
            if triggers.is_empty() || answered {
                println!("threat trigger: ok, {} to answer", triggers.len());
                return ExitCode::SUCCESS;
            }
            println!("threat trigger: change {REGISTER_FILE}, or link an open issue with the label {LABEL}");
            ExitCode::from(1)
        }
    }
}
