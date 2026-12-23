//! Format and never-crash lint gate (`cargo xtask lint-gate`, spec node `ECO.CI.LINT`,
//! CONSTITUTION §8).
//!
//! Five checks over the members of a Cargo workspace:
//!
//! - the formatter in check mode (`LINT-FMT`);
//! - clippy with the denied lints over library and program targets (`LINT-DENIED`);
//! - a token scan of the shipped code ([`scan`]): the macros `panic!`, `todo!`, `unimplemented!`,
//!   `unreachable!`, also imported under another name, and what `unsafe_code` is about
//!   (`LINT-DENIED`), attributes that lower a denied lint (`LINT-LOCAL-ALLOW`), and code that the
//!   scan cannot follow to its file (`LINT-UNSCANNED`);
//! - the `[lints]` tables of the manifests, for a denied lint at `allow` (`LINT-LOCAL-ALLOW`);
//! - the exception list `lint-exceptions.toml` (`LINT-EXCEPTION-SCHEMA`, `LINT-KERNEL-EXCEPTION`).
//!
//! A finding of a crate and lint on the list is printed as a notice and does not fail the gate. An
//! entry that excuses nothing is a notice too.
//! A formatter or clippy that is missing or fails is a finding too (`LINT-TOOL`).
//!
//! Shipped code is every `.rs` file of a member outside `tests/`, `benches/` and `examples/`,
//! without the items under `#[cfg(test)]` or `#[test]` and the files of `#[cfg(test)] mod name;`.
//! A file that a library has for its tests and a program of the same package ships is shipped code.
//! So is a test module behind `#[path]`, and a function under a test attribute other than `#[test]`.
//!
//! `--scan-only` leaves the formatter and clippy out, for a place where both ran already, and
//! says so in its output.

pub mod scan;

use crate::fmt::{load_workspace_packages, unformatted, PackageFmtInfo, DEFAULT_MAX_BATCH_BYTES};
use crate::rel::keys::is_date;
use crate::{parse_layer_map, LayerMap};
use fid_canon::{parse, CValue};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode};

/// CLI usage line for `cargo xtask lint-gate`.
pub const USAGE: &str = "usage: cargo xtask lint-gate [--workspace <dir>] [--scan-only]";

/// The lints that shipped code may not trigger (REQ-ECO.CI.LINT-002).
pub const DENIED: [&str; 7] = [
    "clippy::expect_used",
    "clippy::panic",
    "clippy::todo",
    "clippy::unimplemented",
    "clippy::unreachable",
    "clippy::unwrap_used",
    "unsafe_code",
];

/// Layers no exception may name: the kernel, and the number layer it is built on.
const KERNEL_LAYERS: [&str; 2] = ["num", "kernel"];

/// Name of the exception list in the workspace root.
pub const EXCEPTIONS_FILE: &str = "lint-exceptions.toml";

/// The entry of [`DENIED`] equal to `name`.
fn lint_of(name: &str) -> Option<&'static str> {
    DENIED.iter().find(|l| **l == name).copied()
}

/// The entries of [`DENIED`] that lowering `name` lowers: itself, a group that holds some, or the
/// former name of one, which clippy still takes.
fn lints_of(name: &str) -> &'static [&'static str] {
    const ALL: &[&str] = &DENIED;
    const CLIPPY: &[&str] = &[
        "clippy::expect_used",
        "clippy::panic",
        "clippy::todo",
        "clippy::unimplemented",
        "clippy::unreachable",
        "clippy::unwrap_used",
    ];
    match name {
        "warnings" => ALL,
        "clippy::restriction" => CLIPPY,
        "clippy::option_expect_used" | "clippy::result_expect_used" => &["clippy::expect_used"],
        "clippy::option_unwrap_used" | "clippy::result_unwrap_used" => &["clippy::unwrap_used"],
        _ => ALL.iter().position(|l| *l == name).and_then(|i| ALL.get(i..=i)).unwrap_or_default(),
    }
}

/// Kind of a finding, in the order of its printed name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Code {
    Denied,
    ExceptionSchema,
    Fmt,
    KernelException,
    LocalAllow,
    NotDenied,
    Tool,
    Unscanned,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::Denied => "LINT-DENIED",
            Code::ExceptionSchema => "LINT-EXCEPTION-SCHEMA",
            Code::Fmt => "LINT-FMT",
            Code::KernelException => "LINT-KERNEL-EXCEPTION",
            Code::LocalAllow => "LINT-LOCAL-ALLOW",
            Code::NotDenied => "LINT-NOT-DENIED",
            Code::Tool => "LINT-TOOL",
            Code::Unscanned => "LINT-UNSCANNED",
        }
    }
}

/// One finding. The fields are in the order findings are sorted by.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    /// Relative to the workspace; empty when the finding is about no file.
    pub file: PathBuf,
    /// Counted from 1; 0 when the finding is about the whole file.
    pub line: usize,
    pub code: Code,
    /// The lint, or empty.
    pub lint: String,
    pub text: String,
}

impl Finding {
    fn of_file(file: &Path, code: Code, text: String) -> Finding {
        Finding { file: file.to_path_buf(), line: 0, code, lint: String::new(), text }
    }

    fn tool(text: String) -> Finding {
        Finding::of_file(Path::new(""), Code::Tool, text)
    }
}

/// `path` with `/` on every platform.
fn slashes(path: &Path) -> String {
    let parts: Vec<String> = path
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.join("/")
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if !self.file.as_os_str().is_empty() {
            write!(f, "{}", slashes(&self.file))?;
            if self.line > 0 {
                write!(f, ":{}", self.line)?;
            }
            write!(f, ": ")?;
        }
        write!(f, "{}", self.code.as_str())?;
        if !self.lint.is_empty() {
            write!(f, " {}", self.lint)?;
        }
        write!(f, ": {}", self.text)
    }
}

/// One entry of `lint-exceptions.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exception {
    pub krate: String,
    pub lint: String,
    pub reason: String,
    pub owner: String,
    /// Not compared with today: the gate reads no clock.
    pub review_by: Option<String>,
}

/// Reads the exception list and checks it against the layer map. An entry with a fault is left
/// out of the result, so it excuses nothing.
pub fn read_exceptions(text: &str, map: &LayerMap, members: &BTreeSet<&str>) -> (Vec<Exception>, Vec<Finding>) {
    let file = Path::new(EXCEPTIONS_FILE);
    let schema = |text: String| Finding::of_file(file, Code::ExceptionSchema, text);
    let table = match text.parse::<toml::Table>() {
        Ok(t) => t,
        Err(e) => return (Vec::new(), vec![schema(e.message().to_string())]),
    };
    let mut findings: Vec<Finding> =
        table.keys().filter(|k| *k != "exception").map(|k| schema(format!("unknown key `{k}`"))).collect();
    let entries = match table.get("exception") {
        None => return (Vec::new(), findings),
        Some(toml::Value::Array(a)) => a,
        Some(_) => {
            findings.push(schema("`exception` must be written as [[exception]]".into()));
            return (Vec::new(), findings);
        }
    };
    let mut out: Vec<Exception> = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        let before = findings.len();
        let Some(entry) = entry.as_table() else {
            findings.push(schema(format!("entry {}: not a table", i + 1)));
            continue;
        };
        let name = entry.get("crate").and_then(toml::Value::as_str).unwrap_or_default();
        let at = if name.is_empty() { format!("entry {}", i + 1) } else { format!("entry {} ({name})", i + 1) };
        for k in entry.keys().filter(|k| !["crate", "lint", "reason", "owner", "review_by"].contains(&k.as_str())) {
            findings.push(schema(format!("{at}: unknown key `{k}`")));
        }
        let mut want = |key: &str| match entry.get(key).and_then(toml::Value::as_str) {
            Some(v) if !v.trim().is_empty() => v.to_string(),
            _ => {
                findings.push(schema(format!("{at}: `{key}` is missing or empty")));
                String::new()
            }
        };
        let e = Exception {
            krate: want("crate"),
            lint: want("lint"),
            reason: want("reason"),
            owner: want("owner"),
            review_by: entry.get("review_by").and_then(toml::Value::as_str).map(String::from),
        };
        if entry.contains_key("review_by") && !e.review_by.as_deref().is_some_and(is_date) {
            findings.push(schema(format!("{at}: `review_by` must be a day as \"YYYY-MM-DD\"")));
        }
        if !e.lint.is_empty() && lint_of(&e.lint).is_none() {
            findings.push(schema(format!("{at}: `{}` is not one of the denied lints", e.lint)));
        }
        if !e.krate.is_empty() {
            match map.crates.get(&e.krate) {
                Some(layer) if KERNEL_LAYERS.contains(&layer.as_str()) => findings.push(Finding::of_file(
                    file,
                    Code::KernelException,
                    format!("{at}: the crate is in the layer `{layer}`, where no exception is allowed"),
                )),
                Some(_) if members.contains(e.krate.as_str()) => {}
                _ => findings.push(schema(format!("{at}: no crate of this workspace with a layer in layers.toml"))),
            }
        }
        if out.iter().any(|o| o.krate == e.krate && o.lint == e.lint) {
            findings.push(schema(format!("{at}: a second entry for {}", e.lint)));
        }
        if findings.len() == before {
            out.push(e);
        }
    }
    (out, findings)
}

/// Where the gate runs and what it runs.
#[derive(Debug, Clone)]
pub struct Options {
    pub workspace: PathBuf,
    /// Leave the formatter and clippy out.
    pub scan_only: bool,
    /// Build directory for clippy; Cargo's own choice if `None`.
    pub target_dir: Option<PathBuf>,
}

/// What the gate found, each list sorted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub findings: Vec<Finding>,
    /// Findings that an exception allows, with its reason.
    pub notices: Vec<(Finding, String)>,
    /// Exceptions that excused nothing, as crate and lint. With `scan_only`, not those for clippy.
    pub unused: Vec<(String, String)>,
    pub crates: usize,
    pub files: usize,
}

/// Runs the gate. `Err` when the workspace itself cannot be read.
pub fn run(opts: &Options) -> Result<Report, String> {
    let root = std::path::absolute(&opts.workspace).map_err(|e| format!("{}: {e}", opts.workspace.display()))?;
    let root = without_dots(&root);
    let packages = load_workspace_packages(&root)?;
    let read = |name: &str| std::fs::read_to_string(root.join(name)).map_err(|e| format!("{name}: {e}"));
    let map = parse_layer_map(&read("layers.toml")?)?;
    let members: BTreeSet<&str> = packages.iter().map(|p| p.name.as_str()).collect();
    // No list means no exceptions.
    let list = if root.join(EXCEPTIONS_FILE).exists() { read(EXCEPTIONS_FILE)? } else { String::new() };
    let (exceptions, mut found) = read_exceptions(&list, &map, &members);

    let dirs: Vec<(PathBuf, &str)> = packages.iter().map(|p| (relative(&root, &p.pkg_dir), p.name.as_str())).collect();
    let (mut scanned, files) = scan_packages(&root, &packages)?;
    scanned.extend(check_manifests(&root, &packages)?);
    if !opts.scan_only {
        found.extend(check_format(&root));
        for f in run_clippy(&root, opts.target_dir.as_deref()) {
            // The scan has its own finding for a macro that clippy sees as well.
            if !scanned.iter().any(|s| (&s.file, s.line, s.code, &s.lint) == (&f.file, f.line, f.code, &f.lint)) {
                scanned.push(f);
            }
        }
    }
    let mut report = Report { crates: packages.len(), files, ..Report::default() };
    for f in scanned {
        let krate = crate_of(&dirs, &f.file);
        let allowed =
            exceptions.iter().find(|e| !f.lint.is_empty() && e.lint == f.lint && Some(e.krate.as_str()) == krate);
        match allowed {
            Some(e) => report.notices.push((f, e.reason.clone())),
            None => found.push(f),
        }
    }
    let only_clippy = ["clippy::expect_used", "clippy::unwrap_used"];
    for e in &exceptions {
        let used = report.notices.iter().any(|(f, _)| f.lint == e.lint && crate_of(&dirs, &f.file) == Some(&e.krate));
        if !used && !(opts.scan_only && only_clippy.contains(&e.lint.as_str())) {
            report.unused.push((e.krate.clone(), e.lint.clone()));
        }
    }
    report.unused.sort();
    found.sort();
    found.dedup();
    report.notices.sort();
    report.notices.dedup();
    report.findings = found;
    Ok(report)
}

/// `path` with its `..` parts worked out, as Cargo prints paths.
fn without_dots(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        if c == Component::ParentDir {
            out.pop();
        } else {
            out.push(c);
        }
    }
    out
}

/// `path` relative to `root`, or `path` itself when it is elsewhere.
fn relative(root: &Path, path: &Path) -> PathBuf {
    path.strip_prefix(root).unwrap_or(path).to_path_buf()
}

/// [`relative`] for a path that a tool worked out, with links followed or in Windows' `\\?\` form.
fn relative_real(root: &Path, path: &Path) -> PathBuf {
    match (std::fs::canonicalize(root), std::fs::canonicalize(root.join(path))) {
        (Ok(r), Ok(p)) => relative(&r, &p),
        _ => relative(root, path),
    }
}

/// The member whose directory holds `file`: the deepest, for a member inside another one.
pub fn crate_of<'a>(dirs: &[(PathBuf, &'a str)], file: &Path) -> Option<&'a str> {
    dirs.iter().filter(|(d, _)| file.starts_with(d)).max_by_key(|(d, _)| d.components().count()).map(|(_, n)| *n)
}

/// Scans the shipped code of every member, on all processors. Also gives the number of files read.
fn scan_packages(root: &Path, packages: &[PackageFmtInfo]) -> Result<(Vec<Finding>, usize), String> {
    // A module can be linked from another member, whose own scan reads the file.
    let all: BTreeSet<PathBuf> = packages.iter().flat_map(|p| shipped_files(p).map(|f| relative(root, f))).collect();
    let workers = std::thread::available_parallelism().map_or(1, usize::from).min(packages.len()).max(1);
    let all = &all;
    let parts = std::thread::scope(|s| {
        let threads: Vec<_> = (0..workers)
            .map(|w| s.spawn(move || scan_some(root, packages.iter().skip(w).step_by(workers), all)))
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().unwrap_or_else(|_| Err("the scan stopped".into())))
            .collect::<Result<Vec<_>, String>>()
    })?;
    // The caller sorts the findings, so the number of processors does not show in the output.
    let files = parts.iter().map(|(_, n)| n).sum();
    Ok((parts.into_iter().flat_map(|(f, _)| f).collect(), files))
}

/// The files of a member that are not only for its tests, benches and examples.
fn shipped_files(p: &PackageFmtInfo) -> impl Iterator<Item = &PathBuf> {
    p.files.iter().filter(|path| {
        let first = path.strip_prefix(&p.pkg_dir).ok().and_then(|r| r.components().next());
        !matches!(first, Some(Component::Normal(d)) if d == "tests" || d == "benches" || d == "examples")
    })
}

fn scan_some<'a>(
    root: &Path,
    packages: impl Iterator<Item = &'a PackageFmtInfo>,
    all: &BTreeSet<PathBuf>,
) -> Result<(Vec<Finding>, usize), String> {
    let mut findings = Vec::new();
    let mut files = 0;
    for p in packages {
        let mut of_crate = Vec::new();
        let mut test_modules = Vec::new();
        let mut shipped = BTreeSet::new();
        let mut read = BTreeSet::new();
        let mut linked = Vec::new();
        for path in shipped_files(p) {
            let file = relative(root, path);
            let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", slashes(&file)))?;
            let s = scan::scan(&file, &text);
            files += 1;
            of_crate.extend(s.findings);
            test_modules.extend(s.test_modules);
            shipped.extend(s.shipped_modules);
            linked.extend(s.linked.into_iter().map(|(to, line)| (file.clone(), line, without_dots(&to))));
            read.insert(file);
        }
        for (file, line, to) in linked {
            if read.contains(&to) {
                shipped.insert(to.with_extension(""));
            } else if !all.contains(&to) {
                let text = scan::UNFOLLOWED.to_string();
                of_crate.push(Finding { line, ..Finding::of_file(&file, Code::Unscanned, text) });
            }
        }
        test_modules.retain(|m| !shipped.contains(m));
        of_crate.retain(|f| !test_modules.iter().any(|m| f.file.with_extension("") == *m || f.file.starts_with(m)));
        findings.extend(of_crate);
    }
    Ok((findings, files))
}

/// The denied lints that a table of lints denies or forbids. `warnings = "deny"` is none of them: it
/// makes errors of the lints that warn already, and the denied ones are off unless a table names them.
fn denied_by(lints: Option<&toml::Value>) -> BTreeSet<&'static str> {
    let mut out = BTreeSet::new();
    for (tool, prefix) in [("rust", ""), ("clippy", "clippy::")] {
        let set = lints.and_then(|l| l.get(tool)).and_then(toml::Value::as_table);
        for (name, level) in set.into_iter().flatten() {
            if matches!(level.get("level").unwrap_or(level).as_str(), Some("deny" | "forbid")) {
                let full = format!("{prefix}{}", name.replace('-', "_"));
                out.extend(lints_of(&full).iter().filter(|_| full != "warnings"));
            }
        }
    }
    out
}

/// The denied lints that a manifest sets to `allow`, the members' and the workspace's own, and those
/// that the workspace denies and a member neither inherits nor denies itself.
fn check_manifests(root: &Path, packages: &[PackageFmtInfo]) -> Result<Vec<Finding>, String> {
    let read = |path: &Path| -> Result<(PathBuf, toml::Table), String> {
        let file = relative(root, path);
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", slashes(&file)))?;
        let table = text.parse().map_err(|e| format!("{}: {e}", slashes(&file)))?;
        Ok((file, table))
    };
    let members: BTreeSet<PathBuf> = packages.iter().map(|p| p.pkg_dir.join("Cargo.toml")).collect();
    let top = root.join("Cargo.toml");
    let (_, workspace) = read(&top)?;
    let expected = denied_by(workspace.get("workspace").and_then(|w| w.get("lints")));
    let mut out = Vec::new();
    for path in members.iter().chain(Some(&top).filter(|t| !members.contains(*t))) {
        let (file, table) = read(path)?;
        let own = table.get("lints");
        if members.contains(path) && own.and_then(|l| l.get("workspace")).and_then(toml::Value::as_bool) != Some(true) {
            for lint in expected.difference(&denied_by(own)) {
                let text = "the workspace denies it; set `[lints] workspace = true`, or deny it here".to_string();
                out.push(Finding { lint: (*lint).to_string(), ..Finding::of_file(&file, Code::NotDenied, text) });
            }
        }
        let of_workspace = table.get("workspace").and_then(|w| w.get("lints"));
        for lints in [table.get("lints"), of_workspace].into_iter().flatten() {
            for (tool, prefix) in [("rust", ""), ("clippy", "clippy::")] {
                for (name, level) in lints.get(tool).and_then(toml::Value::as_table).into_iter().flatten() {
                    if level.get("level").unwrap_or(level).as_str() != Some("allow") {
                        continue;
                    }
                    let full = format!("{prefix}{}", name.replace('-', "_"));
                    for lint in lints_of(&full) {
                        let text = format!("`{full} = \"allow\"` in a manifest");
                        out.push(Finding { lint: lint.to_string(), ..Finding::of_file(&file, Code::LocalAllow, text) });
                    }
                }
            }
        }
    }
    Ok(out)
}

fn check_format(root: &Path) -> Vec<Finding> {
    match unformatted(root, DEFAULT_MAX_BATCH_BYTES) {
        Ok(files) => files
            .iter()
            .map(|f| {
                Finding::of_file(&relative_real(root, f), Code::Fmt, "not formatted; run `cargo xtask fmt`".into())
            })
            .collect(),
        Err(e) => vec![Finding::tool(format!("the formatter: {e}"))],
    }
}

/// Runs clippy over the default targets (no tests, benches or examples) with the denied clippy
/// lints as warnings, so one finding does not hide those of the crates that depend on it.
/// `unsafe_code` is the scan's: a workspace that forbids it lets no flag change it.
fn run_clippy(root: &Path, target_dir: Option<&Path>) -> Vec<Finding> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut cmd = Command::new(cargo);
    cmd.current_dir(root).args(["clippy", "--workspace", "--message-format=json"]);
    if let Some(d) = target_dir {
        cmd.arg("--target-dir").arg(d);
    }
    cmd.arg("--");
    for lint in DENIED.iter().filter(|l| l.starts_with("clippy::")) {
        cmd.args(["-W", lint]);
    }
    let out = match cmd.output() {
        Ok(o) => o,
        Err(e) => return vec![Finding::tool(format!("clippy: {e}"))],
    };
    let mut findings = match clippy_findings(root, &String::from_utf8_lossy(&out.stdout)) {
        Ok(f) => f,
        Err(e) => vec![Finding::tool(format!("clippy: {e}"))],
    };
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let why = err.lines().rfind(|l| l.trim_start().starts_with("error")).unwrap_or("no reason given").trim();
        findings.push(Finding::tool(format!("clippy did not finish ({why})")));
    }
    findings
}

/// The denied lints in clippy's JSON output, one message per line.
fn clippy_findings(root: &Path, output: &str) -> Result<Vec<Finding>, String> {
    fn get<'a>(v: &'a CValue, k: &str) -> Option<&'a CValue> {
        match v {
            CValue::Obj(o) => o.get(k),
            _ => None,
        }
    }
    fn text(v: Option<&CValue>) -> Option<&str> {
        match v {
            Some(CValue::Str(s)) => Some(s),
            _ => None,
        }
    }
    let mut out = Vec::new();
    for line in output.lines().filter(|l| l.starts_with('{')) {
        let v = parse(line.as_bytes()).map_err(|e| format!("a message cannot be read: {e}"))?;
        let Some(message) = get(&v, "message") else { continue };
        let Some(lint) = get(message, "code").and_then(|c| text(get(c, "code"))).and_then(lint_of) else { continue };
        let span = match get(message, "spans") {
            Some(CValue::Arr(spans)) => spans.iter().find(|s| get(s, "is_primary") == Some(&CValue::Bool(true))),
            _ => None,
        };
        let file = span.and_then(|s| text(get(s, "file_name"))).unwrap_or_default();
        let line = match span.and_then(|s| get(s, "line_start")) {
            Some(CValue::Num(n)) => n.to_string().parse().unwrap_or(0),
            _ => 0,
        };
        out.push(Finding {
            file: relative(root, Path::new(file)),
            line,
            code: Code::Denied,
            lint: lint.to_string(),
            text: text(get(message, "message")).unwrap_or_default().to_string(),
        });
    }
    Ok(out)
}

/// The text the gate prints.
pub fn render(r: &Report, scan_only: bool) -> String {
    let mut lines: Vec<String> = r.findings.iter().map(Finding::to_string).collect();
    lines.extend(r.notices.iter().map(|(f, why)| format!("notice: {f} (allowed: {why})")));
    for (krate, lint) in &r.unused {
        lines.push(format!("notice: {EXCEPTIONS_FILE}: the exception for {krate} and {lint} excuses nothing"));
    }
    if scan_only {
        lines.push("notice: --scan-only: the formatter and clippy did not run".into());
    }
    let what = format!("{} crates, {} files of shipped code", r.crates, r.files);
    lines.push(match r.findings.len() {
        0 => format!("lint-gate: ok ({what})"),
        n => format!("lint-gate: {n} finding(s) ({what})"),
    });
    lines.join("\n") + "\n"
}

/// CLI entry point. Exit 0: pass; 1: findings; 2: usage error or an unreadable workspace.
pub fn cli(args: &[String]) -> ExitCode {
    let mut opts = Options { workspace: PathBuf::from("."), scan_only: false, target_dir: None };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--scan-only" => opts.scan_only = true,
            "--workspace" => match it.next() {
                Some(v) => opts.workspace = PathBuf::from(v),
                None => {
                    eprintln!("lint-gate: --workspace requires a directory\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    match run(&opts) {
        Ok(r) => {
            print!("{}", render(&r, opts.scan_only));
            ExitCode::from(u8::from(!r.findings.is_empty()))
        }
        Err(e) => {
            eprintln!("lint-gate: {e}");
            ExitCode::from(2)
        }
    }
}
