//! What the spec calls built is there for a user: every command that a node with `built_in` names in its `cli` and
//! `mcp` is offered by `fid` and by `fid mcp`, or stands in `not_offered.txt` with a reason in plain words.
//!
//! The list can only get shorter: a command that is offered now has to leave it, and [`LEFT`] is its exact length, so
//! a longer list is seen in the change that makes it longer.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_cli::tree::RESERVED_HOST_SUBCOMMANDS;
use fid_compose::mcp::served_surface;
use fid_compose::{workspace_defs, Composition, UNWIRED};
use fid_registry::Surface;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// How many commands are in the list.
const LEFT: usize = 116;
const LIST: &str = include_str!("not_offered.txt");
/// Why a command is not offered: nobody connected it, it is meant for other code only, it needs a device, another of
/// our programs has it, it belongs to the commercial product, or an assistant is not to have it.
const KINDS: [&str; 6] = ["not wired", "library", "device", "other program", "commercial", "not for assistants"];
const SURFACES: [&str; 2] = ["fid", "fid mcp"];

/// By command and surface: the nodes that say it is built.
type Named = BTreeMap<(String, &'static str), Vec<String>>;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn nodes(dir: &Path, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            nodes(&path, out);
        } else if path.file_name().is_some_and(|n| n == "NODE.md") {
            out.push(std::fs::read_to_string(&path).unwrap());
        }
    }
}

/// The list `key: [a, b]` in the front matter of a node.
fn list(node: &str, key: &str) -> Vec<String> {
    let front = node.split("---").nth(1).unwrap_or_default();
    let line = front.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':'));
    let inner = line.and_then(|l| l.trim().strip_prefix('[')?.strip_suffix(']')).unwrap_or_default();
    inner.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

/// The command that a `cli` entry names: `Ok(None)` for one of a program other than `fid`, and for one that `fid` has
/// without a registry entry.
fn typed(entry: &str) -> Result<Option<String>, String> {
    let words: Vec<&str> = entry.split_whitespace().collect();
    match words.as_slice() {
        // The whole program, and one of ours with a crate or a program of its own.
        ["fid", "*"] => Ok(None),
        [program, ..] if program.starts_with("fid-") => Ok(None),
        ["fid", host, ..] if RESERVED_HOST_SUBCOMMANDS.contains(host) => Ok(None),
        // The bare form of a domain with one main command, which stands beside it.
        ["fid", _] => Ok(None),
        ["fid", domain, verb] => Ok(Some(format!("{domain}.{}", verb.replace('-', "_")))),
        _ => Err(format!("`{entry}` is no command line of fid")),
    }
}

fn named() -> Named {
    let (mut all, mut out) = (Vec::new(), Named::new());
    nodes(&root().join("spec"), &mut all);
    let mut built = 0;
    for node in all.iter().filter(|n| !list(n, "built_in").is_empty()) {
        built += 1;
        let id = node.lines().find_map(|l| l.strip_prefix("id: ")).unwrap().to_string();
        for entry in list(node, "cli") {
            if let Some(command) = typed(&entry).unwrap_or_else(|why| panic!("{id}: {why}")) {
                out.entry((command, "fid")).or_default().push(id.clone());
            }
        }
        for tool in list(node, "mcp") {
            let (domain, verb) = tool.split_once('_').unwrap_or_else(|| panic!("{id}: `{tool}` is no name of a tool"));
            // Tools that the MCP server itself answers.
            if domain != "tools" {
                out.entry((format!("{domain}.{verb}"), "fid mcp")).or_default().push(id.clone());
            }
        }
    }
    assert!(built > 800, "only {built} built nodes were read");
    out
}

/// The commands with a handler, by surface.
fn offered() -> BTreeSet<(String, &'static str)> {
    let wired = Composition::workspace().unwrap().wired().unwrap();
    let mut out = BTreeSet::new();
    for def in workspace_defs().unwrap() {
        if !wired.contains(&format!("{}@{}", def.id, def.major)) {
            continue;
        }
        if def.exposure.contains(&Surface::Cli) {
            out.insert((def.id.clone(), "fid"));
        }
    }
    // Not what may be shown to an assistant, but what one of the servers really has.
    let surface = served_surface().unwrap();
    let served = surface.profiles().profiles.iter().flat_map(|p| p.served.iter());
    out.extend(served.map(|c| (c.as_str().split('@').next().unwrap_or_default().to_string(), "fid mcp")));
    out
}

/// The rows of the list: command, surfaces, kind and reason.
fn rows() -> Vec<(String, Vec<&'static str>, &'static str, &'static str)> {
    let lines = LIST.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#'));
    lines
        .map(|line| {
            let parts: Vec<&'static str> = line.split('|').map(str::trim).collect();
            let [command, surfaces, kind, reason] = parts.as_slice() else { panic!("four parts: {line}") };
            (command.to_string(), surfaces.split(", ").collect(), *kind, *reason)
        })
        .collect()
}

#[test]
fn what_is_built_is_offered_or_listed() {
    let (named, offered, rows) = (named(), offered(), rows());
    let listed: BTreeSet<(String, &str)> =
        rows.iter().flat_map(|(c, on, ..)| on.iter().map(|s| (c.clone(), *s))).collect();
    let unwired: BTreeSet<String> =
        UNWIRED.iter().map(|(id, _)| id.split('@').next().unwrap_or(id).to_string()).collect();
    let mut wrong = Vec::new();
    for ((command, surface), nodes) in &named {
        let key = (command.clone(), *surface);
        if !offered.contains(&key) && !listed.contains(&key) {
            wrong.push(format!(
                "{} says that {command} is built, and `{surface}` does not have it",
                nodes.join(" and ")
            ));
        }
    }
    for command in unwired.iter().filter(|c| !rows.iter().any(|(listed, ..)| listed == *c)) {
        wrong.push(format!("{command} is in the help of `fid` and does not work, and it is not in the list"));
    }
    for (command, surface) in &listed {
        let key = (command.clone(), *surface);
        if offered.contains(&key) {
            wrong.push(format!("`{surface}` has {command} now: take it off the list"));
        } else if !named.contains_key(&key) && !unwired.contains(command) {
            wrong.push(format!("no built node names {command} for `{surface}`, and `fid` does not either"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_list_says_why() {
    let rows = rows();
    let commands: BTreeSet<&String> = rows.iter().map(|r| &r.0).collect();
    assert_eq!(commands.len(), rows.len(), "one row for each command");
    assert_eq!(rows.len(), LEFT, "the length of the list has changed: say so here");
    for (command, surfaces, kind, reason) in &rows {
        assert!(surfaces.iter().all(|s| SURFACES.contains(s)), "{command}: {surfaces:?}");
        assert!(KINDS.contains(kind), "{command}: {kind}");
        assert!(reason.split_whitespace().count() >= 5 && reason.ends_with('.'), "{command}: {reason}");
    }
}
