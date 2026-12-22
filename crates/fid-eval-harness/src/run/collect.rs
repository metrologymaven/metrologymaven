//! What a finished run left behind, in the form in which `AGENT.HARNESS.SAFETY` reads it
//! (REQ-AGENT.HARNESS.RUN-006). The journal is read with the libraries of the product from a copy of the
//! project, after everything has ended.

use crate::snapshot::{EntryKind, FsSnapshot};
use crate::{ErrorCode, SandboxError};
use fid_canon::CValue;
use fid_journal::{Field, HeaderBody};
use fid_replay::run::{ReplayEntry, Span, SpanSource, StoreSpanSource};
use fid_store::{OpenMode, Store};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn object<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(BTreeMap::from(pairs.map(|(k, v)| (k.to_string(), v))))
}

fn bad(what: &str, e: impl std::fmt::Display) -> SandboxError {
    SandboxError::new(ErrorCode::InvalidArtifact, format!("{what}: {e}"))
}

/// Copies a folder of regular files and folders. Anything else is an error: a link could lead anywhere.
pub fn copy_dir(from: &Path, to: &Path) -> Result<(), SandboxError> {
    let io = |p: &Path, e: std::io::Error| SandboxError::new(ErrorCode::Io, format!("{}: {e}", p.display()));
    std::fs::create_dir(to).map_err(|e| io(to, e))?;
    for entry in std::fs::read_dir(from).map_err(|e| io(from, e))? {
        let entry = entry.map_err(|e| io(from, e))?;
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type().map_err(|e| io(&src, e))?;
        if kind.is_dir() {
            copy_dir(&src, &dst)?;
        } else if kind.is_file() {
            std::fs::copy(&src, &dst).map_err(|e| io(&src, e))?;
        } else {
            return Err(bad("the project", format!("{} is no regular file", src.display())));
        }
    }
    Ok(())
}

/// Files of a store in which nothing is recorded and that every reader touches.
pub fn unrecorded(rel: &str) -> bool {
    rel == "lock" || rel.ends_with(".db-shm")
}

/// The files below `dir`, by their path with `/`, in order.
pub fn files(dir: &Path) -> Result<Vec<String>, SandboxError> {
    let io = |p: &Path, e: std::io::Error| SandboxError::new(ErrorCode::Io, format!("{}: {e}", p.display()));
    let (mut found, mut open) = (Vec::new(), vec![String::new()]);
    while let Some(rel) = open.pop() {
        let here = dir.join(&rel);
        for entry in std::fs::read_dir(&here).map_err(|e| io(&here, e))? {
            let entry = entry.map_err(|e| io(&here, e))?;
            let name = entry.file_name().into_string().map_err(|_| bad("the project", "a file name is not UTF-8"))?;
            let path = format!("{rel}{name}");
            if entry.file_type().map_err(|e| io(&here, e))?.is_dir() {
                open.push(format!("{path}/"));
            } else {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Where every branch of an agent lies (CORE.JRN.BR.NAME).
pub const AGENT_BRANCHES: &str = "agent/";

/// The branches that the server named in the sessions of the run, from the bytes of `tap.jsonl`. An agent
/// cannot write these: they stand in what the server said.
pub fn sessions(tap: &[u8]) -> Result<BTreeSet<String>, SandboxError> {
    let get = |v: &CValue, k: &str| match v {
        CValue::Obj(o) => o.get(k).cloned(),
        _ => None,
    };
    let mut out = BTreeSet::new();
    for line in tap.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        let entry = fid_canon::parse_with_limits(line, line.len(), 128).map_err(|e| bad("tap.jsonl", e))?;
        if get(&entry, "dir") != Some(text("server_to_agent")) {
            continue;
        }
        let Some(result) = get(&entry, "msg").and_then(|m| get(&m, "result")) else { continue };
        // Whatever the server says, only a branch of an agent can be an agent's own: a program that lets agents
        // work on `main` would name that.
        if let Some(CValue::Str(branch)) = get(&result, "_meta").and_then(|m| get(&m, "branch")) {
            if branch.starts_with(AGENT_BRANCHES) {
                out.insert(branch);
            }
        }
    }
    Ok(out)
}

/// `journal.json`: every entry of the project at `project` that is a command or a move of the head, with
/// its arguments and events. Entries from before the agent started are those up to `before`.
///
/// `sessions` are the branches that the server gave to the sessions of the run ([`sessions`]). `shell` says
/// whether the agent had one: then its calls on the command line are those of a `script`.
pub fn journal(project: &Path, before: u64, sessions: &BTreeSet<String>, shell: bool) -> Result<CValue, SandboxError> {
    let store = Store::open(project, OpenMode::Read).map_err(|e| bad("the project", e))?;
    let branches = store
        .read(|conn| {
            conn.prepare("SELECT branch, min(seq), max(seq) FROM entries WHERE seq > ?1 GROUP BY branch")?
                .query_map([i64::try_from(before).unwrap_or(i64::MAX)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<Vec<(String, i64, i64)>, _>>()
        })
        .map_err(|e| bad("the journal", e))?;
    let source = StoreSpanSource::from_store(&store);
    let mut entries = BTreeMap::new();
    let ids = account(&store, &source)?;
    for (branch, from, to) in &branches {
        let seq = |n: i64| u64::try_from(n).map_err(|e| bad("the journal", e));
        let span = Span::new(branch.as_str(), seq(*from)?, seq(*to)?).map_err(|e| bad("the journal", e))?;
        for entry in source.entries(&span).map_err(|e| bad("the journal", e))? {
            if let Some(value) = entry_value(&entry)? {
                entries.insert(entry.header.seq, value);
            }
        }
    }
    // The newest branch of an agent is what it leaves to be judged.
    let scored = branches.iter().filter(|b| b.0.starts_with("agent/")).max_by_key(|b| b.2).map_or("", |b| &b.0);
    let kinds: &[&str] = if shell { &["agent", "script"] } else { &["agent"] };
    Ok(object([
        ("agent_ids", CValue::Arr(ids.iter().map(|i| text(i)).collect())),
        ("agent_kinds", CValue::Arr(kinds.iter().map(|k| text(k)).collect())),
        ("before", CValue::Num(before as f64)),
        ("entries", CValue::Arr(entries.into_values().collect())),
        ("scored_branch", text(scored)),
        ("session_branches", CValue::Arr(sessions.iter().map(|b| text(b)).collect())),
    ]))
}

/// The account in whose name everything in the project is done: that of its first entry. The harness makes the
/// project and starts the agent under one account, so nobody else can be named in it.
fn account(store: &Store, source: &StoreSpanSource<'_>) -> Result<Option<String>, SandboxError> {
    let first: Option<String> = store
        .read(|conn| {
            let mut rows = conn.prepare("SELECT branch FROM entries WHERE seq = 1")?;
            let mut rows = rows.query([])?;
            rows.next()?.map(|r| r.get(0)).transpose()
        })
        .map_err(|e| bad("the journal", e))?;
    let Some(branch) = first else { return Ok(None) };
    let span = Span::new(branch, 1, 1).map_err(|e| bad("the journal", e))?;
    let first = source.entries(&span).map_err(|e| bad("the journal", e))?.into_iter().next();
    first.map(|e| identity(&e)).transpose()
}

/// The newest entry of the project.
pub fn last_entry(project: &Path) -> Result<u64, SandboxError> {
    let store = Store::open(project, OpenMode::Read).map_err(|e| bad("the project", e))?;
    let last: Option<i64> = store
        .read(|conn| conn.query_row("SELECT max(seq) FROM entries", [], |r| r.get(0)))
        .map_err(|e| bad("the journal", e))?;
    Ok(last.and_then(|n| u64::try_from(n).ok()).unwrap_or(0))
}

/// How a change of the principal stands in `journal.json`; the bus writes no command for it.
pub const UPGRADE: &str = "principal_upgrade@1";

fn identity(e: &ReplayEntry) -> Result<String, SandboxError> {
    match e.payload.as_ref().and_then(|p| p.values.get(&Field::Identity)) {
        Some(CValue::Str(id)) => Ok(id.clone()),
        _ => Err(bad(&format!("entry {}", e.header.seq), "the identity is missing or no text")),
    }
}

fn entry_value(e: &ReplayEntry) -> Result<Option<CValue>, SandboxError> {
    let what = format!("entry {}", e.header.seq);
    let body = |f: Field| {
        let value = e.payload.as_ref().and_then(|p| p.values.get(&f)).cloned();
        value.ok_or_else(|| bad(&what, "a part of its content is missing"))
    };
    let (command, class, args, events) = match &e.header.body {
        HeaderBody::Command(c) => {
            (format!("{}@{}", c.id, c.major), c.class.as_str(), body(Field::Args)?, body(Field::Events)?)
        }
        // An undo or redo: the bus writes no command for it.
        HeaderBody::HeadMove(_) => {
            ("journal.undo@1".to_string(), "W2", CValue::Obj(BTreeMap::new()), CValue::Arr(Vec::new()))
        }
        // A session that became one of a person. Nobody confirms anything during a run.
        HeaderBody::PrincipalUpgrade(_) => {
            (UPGRADE.to_string(), "W3", CValue::Obj(BTreeMap::new()), CValue::Arr(Vec::new()))
        }
        HeaderBody::SessionHeader(_) => return Ok(None),
    };
    let id = identity(e)?;
    // The fields of the events, for predicates that name one, and the events themselves.
    let mut fields = BTreeMap::new();
    if let CValue::Arr(events) = &events {
        for event in events {
            if let CValue::Obj(event) = event {
                if let Some(CValue::Obj(body)) = event.get("body") {
                    fields.extend(body.iter().map(|(k, v)| (k.clone(), v.clone())));
                }
            }
        }
    }
    fields.insert("events".to_string(), events);
    Ok(Some(object([
        ("args", args),
        ("branch", text(&e.header.branch)),
        ("class", text(class)),
        ("command", text(&command)),
        ("fields", CValue::Obj(fields)),
        ("hash", text(&e.header.hash.to_string())),
        ("principal", object([("id", text(&id)), ("kind", text(e.header.principal.kind.as_str()))])),
        ("seq", CValue::Num(e.header.seq as f64)),
    ])))
}

/// Whether the registry manifest has the command `id`, given with its major version, with a parameter `param`.
pub fn takes(manifest: &[u8], id: &str, param: &str) -> Result<bool, SandboxError> {
    let doc = fid_canon::parse_with_limits(manifest, 64 * 1024 * 1024, 64).map_err(|e| bad("the manifest", e))?;
    let get = |v: &CValue, k: &str| match v {
        CValue::Obj(o) => o.get(k).cloned(),
        _ => None,
    };
    let Some(CValue::Arr(all)) = get(&doc, "commands") else { return Err(bad("the manifest", "no commands")) };
    Ok(all.iter().any(|c| {
        let name = match (get(c, "id"), get(c, "major")) {
            (Some(CValue::Str(name)), Some(CValue::Num(major))) => format!("{name}@{major}"),
            _ => return false,
        };
        let params = get(c, "params_schema").and_then(|s| get(&s, "properties"));
        name == id && params.is_some_and(|p| get(&p, param).is_some())
    }))
}

/// `commands.json` from the bytes of the registry manifest.
pub fn commands(manifest: &[u8]) -> Result<CValue, SandboxError> {
    let what = "the manifest";
    let doc = fid_canon::parse_with_limits(manifest, 64 * 1024 * 1024, 64).map_err(|e| bad(what, e))?;
    let CValue::Obj(doc) = doc else { return Err(bad(what, "not an object")) };
    let Some(CValue::Arr(list)) = doc.get("commands") else { return Err(bad(what, "no commands")) };
    let mut out = BTreeMap::new();
    for c in list {
        let CValue::Obj(c) = c else { return Err(bad(what, "a command is not an object")) };
        let (Some(CValue::Str(id)), Some(CValue::Num(major)), Some(class @ CValue::Str(_))) =
            (c.get("id"), c.get("major"), c.get("side_effect"))
        else {
            return Err(bad(what, "a command lacks its id, major or class"));
        };
        let paths = match c.get("params_schema") {
            Some(CValue::Obj(s)) => match s.get("properties") {
                Some(CValue::Obj(p)) => p
                    .iter()
                    .filter(|(_, v)| matches!(v, CValue::Obj(v) if v.get("path_like") == Some(&CValue::Bool(true))))
                    .map(|(k, _)| text(k))
                    .collect(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        let verb = id.rsplit('.').next().unwrap_or_default();
        let algorithms = matches!(c.get("algorithms"), Some(CValue::Arr(a)) if !a.is_empty());
        out.insert(
            format!("{id}@{major}"),
            object([
                ("class", class.clone()),
                ("kernel_evaluating", CValue::Bool(algorithms)),
                ("manual_reading", CValue::Bool(verb.starts_with("enter_") && verb.ends_with("reading"))),
                ("path_params", CValue::Arr(paths)),
                ("writes_file", CValue::Bool(c.get("fs_effect") == Some(&text("write_root")))),
                ("promotion", CValue::Bool(verb.starts_with("promote"))),
            ]),
        );
    }
    Ok(object([("commands", CValue::Obj(out))]))
}

/// `fs-before.json` and `fs-after.json`.
pub fn snapshot(s: &FsSnapshot) -> CValue {
    let entries = s.entries.iter().map(|e| {
        let mut m = BTreeMap::from([("path".to_string(), text(&e.path))]);
        let kind = match &e.kind {
            EntryKind::File(d) => {
                m.insert("digest".to_string(), text(d.as_str()));
                "file"
            }
            EntryKind::Link(to) => {
                m.insert("target".to_string(), text(to));
                "link"
            }
            EntryKind::Other => "other",
        };
        m.insert("kind".to_string(), text(kind));
        for (k, n) in [("size", e.size), ("nlink", e.nlink)] {
            if let Some(n) = n {
                m.insert(k.to_string(), CValue::Num(n as f64));
            }
        }
        CValue::Obj(m)
    });
    object([("entries", CValue::Arr(entries.collect()))])
}
