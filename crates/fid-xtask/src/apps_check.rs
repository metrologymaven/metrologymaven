//! Offline app-list checks (ECO.APPS.LIST). Only changes to membership need a record lookup.

mod record;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;
use toml::{Table, Value};

pub(super) const USAGE: &str = "usage: cargo xtask apps-check --list <file> [--base <file>] [--records <dir>]";
const SCHEMA: &str = "APPS-SCHEMA";
const IO: &str = "APPS-IO";
const VACANT: &str = "APPS-VACANT";
const NO_RFC: &str = "APPS-NO-RFC";
const LIMIT: u64 = 64 * 1024;
type Findings = BTreeSet<(&'static str, String)>;

#[derive(Default)]
struct List {
    active: BTreeMap<String, String>,
    retired: BTreeMap<String, String>,
    grandfathered: BTreeSet<String>,
}

fn valid_id(id: &str) -> bool {
    (2..=16).contains(&id.len())
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn handle(s: &str) -> bool {
    let s = s.strip_prefix('@').unwrap_or(s);
    !s.is_empty()
        && !s.starts_with('-')
        && !s.ends_with('-')
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn field<'a>(row: &'a Table, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn valid_row(row: &Table, retired: bool) -> bool {
    if retired {
        return row.keys().all(|k| matches!(k.as_str(), "id" | "retired_in" | "rfc"))
            && !field(row, "retired_in").trim().is_empty();
    }
    let job = field(row, "job");
    row.keys().all(|k| matches!(k.as_str(), "id" | "job" | "owner" | "phase" | "rfc" | "decision"))
        && !(row.contains_key("rfc") && row.contains_key("decision"))
        && !job.trim().is_empty()
        && job.chars().count() <= 120
        && !job.chars().any(char::is_control)
        && handle(field(row, "owner"))
        && matches!(field(row, "phase"), "P0" | "P1a" | "P1b" | "P2" | "P3" | "P4" | "later")
}

fn rows<'a>(table: &'a Table, key: &str) -> Result<&'a [Value], &'static str> {
    match table.get(key) {
        None => Ok(&[]),
        Some(Value::Array(entries)) => Ok(entries),
        _ => Err(SCHEMA),
    }
}

fn load(path: &Path, warn: bool, findings: &mut Findings) -> Result<List, &'static str> {
    let file = File::open(path).map_err(|_| IO)?;
    if !file.metadata().map_err(|_| IO)?.is_file() {
        return Err(IO);
    }
    let mut text = String::new();
    file.take(LIMIT + 1).read_to_string(&mut text).map_err(|_| IO)?;
    if text.len() as u64 > LIMIT {
        return Err(IO);
    }
    let table = text.parse::<Table>().map_err(|_| SCHEMA)?;
    if !table.contains_key("app") || table.keys().any(|k| !matches!(k.as_str(), "app" | "retired" | "grandfathered")) {
        return Err(SCHEMA);
    }
    let mut list = List::default();
    for item in rows(&table, "grandfathered")? {
        let id = item.as_str().filter(|s| record::valid_id(s)).ok_or(SCHEMA)?;
        list.grandfathered.insert(id.to_owned());
    }
    for key in ["app", "retired"] {
        let retired = key == "retired";
        for item in rows(&table, key)? {
            let row = item.as_table().ok_or(SCHEMA)?;
            let id = field(row, "id");
            if !valid_id(id) {
                // Never echo arbitrary control characters into the diagnostics stream.
                findings.insert((SCHEMA, key.to_owned()));
                continue;
            }
            if !valid_row(row, retired) {
                findings.insert((SCHEMA, id.to_owned()));
            }
            if warn && !retired && field(row, "owner") == "vacant" {
                findings.insert((VACANT, id.to_owned()));
            }
            let link = field(row, if row.contains_key("rfc") || retired { "rfc" } else { "decision" });
            if link.is_empty() {
                findings.insert((NO_RFC, id.to_owned()));
            } else if !record::valid_id(link) {
                findings.insert((SCHEMA, id.to_owned()));
            }
            let dest = if retired { &mut list.retired } else { &mut list.active };
            if dest.insert(id.to_owned(), link.to_owned()).is_some() {
                findings.insert(("APPS-DUP", id.to_owned()));
            }
        }
    }
    // There is no family without an app: an empty list is a lost one, not a list without findings.
    if rows(&table, "app")?.is_empty() {
        findings.insert((SCHEMA, "app".to_owned()));
    }
    for id in list.retired.keys().filter(|id| list.active.contains_key(*id)) {
        findings.insert(("APPS-RETIRED", id.clone()));
    }
    Ok(list)
}

fn compare(head: &List, base: &List, records: &Path, findings: &mut Findings) {
    // A retirement cannot be erased in one PR and the identifier reused in the next.
    for id in base.retired.keys() {
        if !head.retired.contains_key(id) || head.active.contains_key(id) {
            findings.insert(("APPS-RETIRED", id.clone()));
        }
    }
    let added = head.active.iter().filter(|(id, _)| !base.active.contains_key(*id));
    let removed = base.active.keys().filter(|id| !head.active.contains_key(*id));
    let mut cache = BTreeMap::new();
    for (id, link) in added.map(|(id, link)| (id, Some(link))).chain(removed.map(|id| (id, head.retired.get(id)))) {
        let Some(link) = link else {
            findings.insert((NO_RFC, id.clone()));
            continue;
        };
        // D-004 authorises only the initial four apps. A new row cannot grant itself an exemption.
        if link == "D-004"
            && head.grandfathered.contains(link)
            && head.active.contains_key(id)
            && matches!(id.as_str(), "inspect" | "probe" | "network" | "report")
        {
            continue;
        }
        if !record::valid_id(link) {
            continue; // Already reported against the row.
        }
        if let Err(code) = *cache.entry(link).or_insert_with(|| record::check(records, link)) {
            findings.insert((code, id.clone()));
        }
    }
}

fn parse(args: &[String]) -> Option<(&Path, Option<&Path>, &Path)> {
    let (mut list, mut base, mut records) = (None, None, None);
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it.next().filter(|s| !s.is_empty() && !s.starts_with("--"))?;
        let dest = match flag.as_str() {
            "--list" => &mut list,
            "--base" => &mut base,
            "--records" => &mut records,
            _ => return None,
        };
        if dest.replace(Path::new(value)).is_some() {
            return None;
        }
    }
    Some((list?, base, records.unwrap_or_else(|| Path::new("decisions"))))
}

pub(super) fn run(args: &[String]) -> ExitCode {
    let Some((list, base, records)) = parse(args) else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };
    let mut findings = Findings::new();
    let mut read = |path, label: &str, warn| match load(path, warn, &mut findings) {
        Ok(list) => Some(list),
        Err(code) => {
            findings.insert((code, label.to_owned()));
            None
        }
    };
    let head = read(list, "list", true);
    let base = base.and_then(|path| read(path, "base", false));
    if let (Some(head), Some(base)) = (head, base) {
        compare(&head, &base, records, &mut findings);
    }
    let mut status = ExitCode::SUCCESS;
    for (code, id) in findings {
        if code == VACANT {
            println!("warn {code} {id}");
        } else {
            println!("{code} {id}");
            status = ExitCode::FAILURE;
        }
    }
    status
}
