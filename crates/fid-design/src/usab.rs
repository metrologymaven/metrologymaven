//! Release usability evidence (UX.RESEARCH.USAB). Only pseudonymous codes leave the sessions.
use crate::research::{line_has_email, line_has_phone, valid_participant_code};
use fid_canon::{parse, to_canonical_bytes, CValue as V};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};

pub(crate) type Fields = BTreeMap<String, V>;
pub(crate) type Result<T> = std::result::Result<T, String>;
const SCHEMA: &str = "USAB-SCHEMA";

pub(crate) fn obj<const N: usize>(items: [(&str, V); N]) -> V {
    V::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}
pub(crate) fn load(path: &Path, code: &str) -> Result<V> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| "IO read")?
        .take(fid_canon::MAX_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "IO read")?;
    parse(&bytes).map_err(|_| code.to_owned())
}
pub(crate) fn fields(v: &V) -> Result<&Fields> {
    if let V::Obj(m) = v {
        Ok(m)
    } else {
        Err(SCHEMA.into())
    }
}
pub(crate) fn list<'a>(m: &'a Fields, k: &str) -> Result<&'a [V]> {
    if let Some(V::Arr(a)) = m.get(k) {
        Ok(a)
    } else {
        Err(format!("{SCHEMA} {k}"))
    }
}
fn clean(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control) && !line_has_email(s) && !line_has_phone(s)
}
pub(crate) fn text<'a>(m: &'a Fields, k: &str) -> Result<&'a str> {
    if let Some(V::Str(s)) = m.get(k) {
        if clean(s) {
            return Ok(s);
        }
    }
    Err(format!("{SCHEMA} {k}"))
}
fn keys(m: &Fields, allowed: &[&str]) -> Result<()> {
    if m.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err(format!("{SCHEMA} unexpected field"));
    }
    Ok(())
}
fn count(m: &Fields, k: &str) -> Result<f64> {
    if let Some(V::Num(n)) = m.get(k) {
        if *n >= 0. && n.fract() == 0. {
            return Ok(*n);
        }
    }
    Err(format!("{SCHEMA} {k}"))
}
fn strings(values: &[V], k: &str) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for v in values {
        if let V::Str(s) = v {
            if clean(s) && out.insert(s.clone()) {
                continue;
            }
        }
        return Err(format!("{SCHEMA} {k}"));
    }
    if out.is_empty() {
        return Err(format!("{SCHEMA} {k}"));
    }
    Ok(out)
}

#[derive(Default)]
pub(crate) struct Args {
    paths: BTreeMap<String, PathBuf>,
    pub write_history: bool,
    json: bool,
}
impl Args {
    pub fn path(&self, k: &str) -> Result<&Path> {
        self.paths.get(k).map(PathBuf::as_path).ok_or_else(|| format!("usage missing {k}"))
    }
    pub fn optional(&self, k: &str) -> Option<&Path> {
        self.paths.get(k).map(PathBuf::as_path)
    }
    fn parse(args: &[String], sus: bool) -> Result<Self> {
        let mut args = args.iter();
        let mut a = Self::default();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--json" if !a.json => a.json = true,
                "--write-history" if sus && !a.write_history => a.write_history = true,
                k if (if sus {
                    matches!(k, "--sessions" | "--history" | "--issues" | "--out")
                } else {
                    matches!(k, "--root" | "--suite")
                }) && !a.paths.contains_key(k) =>
                {
                    let v = args.next().filter(|s| !s.starts_with("--")).ok_or("usage missing path")?;
                    a.paths.insert(k.to_string(), PathBuf::from(v));
                }
                _ => return Err("usage unexpected argument".into()),
            }
        }
        Ok(a)
    }
}
pub(crate) fn bytes(v: &V) -> Result<Vec<u8>> {
    let mut json = to_canonical_bytes(v).map_err(|_| SCHEMA)?;
    json.push(b'\n');
    Ok(json)
}
/// Exit 1 for rejected evidence and 2 for invocation and filesystem errors.
pub fn run(args: &[String], sus: bool) -> ExitCode {
    let result = Args::parse(args, sus).and_then(|a| {
        let (v, report) = if sus { crate::sus::report(&a)? } else { check(a.path("--root")?, a.path("--suite")?)? };
        let data = if a.json { bytes(&v)? } else { report.into_bytes() };
        std::io::stdout().write_all(&data).map_err(|_| "IO stdout".into())
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if args.iter().any(|s| s == "--json") {
                if let Ok(data) = bytes(&obj([("error", V::Str(e.clone()))])) {
                    let _ = std::io::stdout().write_all(&data);
                }
            } else {
                let _ = writeln!(std::io::stderr(), "{e}");
            }
            if e.starts_with("usage") || e.starts_with("IO ") {
                ExitCode::from(2)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

pub(crate) struct Sessions {
    pub people: BTreeMap<String, Fields>,
    pub release: String,
    pub issues: Option<V>,
}
pub(crate) fn sessions(dir: &Path) -> Result<Sessions> {
    let mut paths = Vec::new();
    for e in fs::read_dir(dir).map_err(|_| "IO directory")? {
        let p = e.map_err(|_| "IO record")?.path();
        if p.extension().is_some_and(|ext| ext == "json") {
            paths.push(p)
        }
    }
    paths.sort();
    let mut set = Sessions { people: BTreeMap::new(), release: String::new(), issues: None };
    for path in paths {
        let V::Obj(m) = load(&path, SCHEMA)? else { return Err(SCHEMA.into()) };
        match text(&m, "format")? {
            "usab-issues@1" if set.issues.is_none() => {
                set.issues = Some(V::Obj(m));
            }
            "usab-session@1" => {
                keys(
                    &m,
                    &[
                        "format",
                        "participant_code",
                        "consent_ref",
                        "release",
                        "protocol_version",
                        "tasks",
                        "sus",
                        "session_date",
                        "publication_date",
                        "release_date",
                    ],
                )?;
                let id = text(&m, "participant_code")?;
                if !valid_participant_code(id) || set.people.contains_key(id) {
                    return Err(format!("{SCHEMA} participant_code"));
                }
                text(&m, "consent_ref")?;
                let r = text(&m, "release")?;
                if !set.release.is_empty() && set.release != r {
                    return Err(format!("{SCHEMA} release"));
                }
                set.release = r.into();
                if text(&m, "protocol_version")? != "ux-research-protocol@1" {
                    return Err(format!("{SCHEMA} protocol_version"));
                }
                set.people.insert(id.into(), m);
            }
            _ => return Err(format!("{SCHEMA} format")),
        }
    }
    Ok(set)
}

fn jobs(suite: &V) -> Result<(BTreeSet<String>, BTreeSet<String>)> {
    let m = fields(suite)?;
    if text(m, "format")? != "acceptance-suite@1" {
        return Err(format!("{SCHEMA} suite"));
    }
    let changed = m.get("changed_apps").map(|_| strings(list(m, "changed_apps")?, "changed_apps")).transpose()?;
    let mut all = Vec::new();
    if m.contains_key("jobs") {
        all.extend(list(m, "jobs")?)
    }
    if m.contains_key("packages") {
        for pkg in list(m, "packages")? {
            all.extend(list(fields(pkg)?, "jobs")?)
        }
    }
    let mut seen = BTreeSet::new();
    let mut known = BTreeSet::new();
    let mut required = BTreeSet::new();
    for j in all {
        let j = fields(j)?;
        let app = text(j, "app")?;
        seen.insert(app.to_owned());
        let id = text(j, "job_id")?;
        if changed.as_ref().is_none_or(|a| a.contains(app)) {
            required.insert(id.to_owned());
        }
        if !known.insert(id.to_owned()) {
            return Err(format!("{SCHEMA} duplicate job_id"));
        }
    }
    if required.is_empty() || changed.is_some_and(|a| !a.is_subset(&seen)) {
        return Err(format!("{SCHEMA} suite jobs"));
    }
    Ok((known, required))
}

pub(crate) fn tasks(m: &Fields) -> Result<BTreeSet<String>> {
    let mut seen = BTreeSet::new();
    for task in list(m, "tasks")? {
        let t = fields(task)?;
        keys(t, &["job_id", "completion", "time_s", "errors", "assists"])?;
        if !seen.insert(text(t, "job_id")?.into()) {
            return Err(format!("{SCHEMA} duplicate job_id"));
        }
        if !matches!(text(t, "completion")?, "success" | "assisted" | "fail") {
            return Err(format!("{SCHEMA} completion"));
        }
        if !matches!(t.get("time_s"),Some(V::Num(n)) if *n>=0.) {
            return Err(format!("{SCHEMA} time_s"));
        }
        count(t, "errors")?;
        count(t, "assists")?;
    }
    if seen.is_empty() {
        return Err(format!("{SCHEMA} tasks"));
    }
    Ok(seen)
}

/// Validate links against actual attempts and retain only aggregate counts for publication.
pub(crate) fn issues(v: &V, s: &Sessions) -> Result<Vec<V>> {
    let m = fields(v)?;
    keys(m, &["format", "issues", "release"])?;
    if text(m, "format")? != "usab-issues@1" || (m.contains_key("release") && text(m, "release")? != s.release) {
        return Err(format!("{SCHEMA} issues"));
    }
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for row in list(m, "issues")? {
        let r = fields(row)?;
        keys(r, &["id", "title", "severity", "tasks", "participants", "node_id", "tracker_ref"])?;
        let id = text(r, "id")?;
        if !seen.insert(id) {
            return Err(format!("{SCHEMA} duplicate issue"));
        }
        let severity = count(r, "severity")?;
        if !(1.0..=4.0).contains(&severity) {
            return Err(format!("{SCHEMA} severity"));
        }
        let node = text(r, "node_id").map_err(|_| format!("USAB-ISSUE-NODE {id}"))?;
        if !node.contains('.')
            || !node.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'.' || b == b'_')
        {
            return Err(format!("USAB-ISSUE-NODE {id}"));
        }
        let tracker = match r.get("tracker_ref") {
            Some(V::Str(t)) if clean(t) => V::Str(t.clone()),
            _ if severity <= 2. => return Err(format!("USAB-ISSUE-UNTRACKED {id}")),
            None | Some(V::Null) => V::Null,
            _ => return Err(format!("{SCHEMA} tracker_ref")),
        };
        let codes = strings(list(r, "participants")?, "participants")?;
        let ids = strings(list(r, "tasks")?, "tasks")?;
        for code in &codes {
            let m = s.people.get(code).ok_or("USAB-SCHEMA participants")?;
            if !ids.is_subset(&tasks(m)?) {
                return Err("USAB-JOB-UNKNOWN issue".into());
            }
        }
        let n = codes.len();
        let summary = obj([
            ("id", V::Str(id.into())),
            ("title", V::Str(text(r, "title")?.into())),
            ("severity", V::Num(severity)),
            ("affected", V::Num(n as f64)),
            ("node_id", V::Str(node.into())),
            ("tracker_ref", tracker),
        ]);
        rows.push(((severity as u8, std::cmp::Reverse(n), id), summary));
    }
    rows.sort_by_key(|(key, _)| *key);
    Ok(rows.into_iter().map(|(_, summary)| summary).collect())
}

fn check(dir: &Path, suite: &Path) -> Result<(V, String)> {
    let (known, required) = jobs(&load(suite, SCHEMA)?)?;
    let data = sessions(dir)?;
    let n = data.people.len();
    if n < 5 {
        return Err(format!("USAB-PARTICIPANTS {n}"));
    }
    for (id, m) in &data.people {
        let seen = tasks(m)?;
        if let Some(j) = seen.difference(&known).next() {
            return Err(format!("USAB-JOB-UNKNOWN {j}"));
        }
        if let Some(j) = required.difference(&seen).next() {
            return Err(format!("{SCHEMA} missing {j} for {id}"));
        }
        crate::sus::score(m).map_err(|_| format!("USAB-SUS-ITEMS {id}"))?;
    }
    let rows = issues(data.issues.as_ref().ok_or("USAB-SCHEMA issues")?, &data)?;
    Ok((
        obj([("ok", V::Bool(true)), ("participants", V::Num(n as f64)), ("issues", V::Num(rows.len() as f64))]),
        format!("{n} participants covered all required jobs.\n"),
    ))
}
