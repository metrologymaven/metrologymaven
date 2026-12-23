//! Who and what can reach the release key (spec node `ECO.REL.SIGN.CUSTODY`).
//!
//! - `cargo xtask rel custody-check --workflows <dir>`: only a job that is bound to the environment
//!   [`ENVIRONMENT`] names the secret [`SECRET`] (REQ-001). GitHub asks the approvers before such a job
//!   starts. A workflow that hands on all secrets at once is refused as well, since it need not name one.
//! - `cargo xtask rel approvers-check --members <json>`: the members of the `release-approver` role, as
//!   GitHub's API lists them, are people (REQ-002). An empty role fails: nobody could approve.
//!
//! - `cargo xtask rel approval-record`: writes `approval.json` (REQ-003) from GitHub's list of the
//!   approvals of a run. The person has to write the digest that the job before the approval printed into
//!   the comment of the approval, and the run has to be of the tag: neither is taken from the caller.
//!
//! The first two only read files. Exit 0: fine; 1: findings, one a line; 2: bad usage or input.

use crate::qual::input;
use crate::rel::runbook::strip_comment;
use crate::rel::sbom::is_valid_time;
use crate::rel::version::parse_tag;
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

pub const ENVIRONMENT: &str = "release-signing";
/// GitHub does not tell secrets apart by case.
pub const SECRET: &str = "RELEASE_SIGNING_KEY";
/// Ways to hand on every secret without naming one, without blanks and in small letters.
const ALL_SECRETS: [&str; 4] = ["secrets:inherit", "tojson(secrets)", "secrets[", "secrets.*"];

pub const USAGE: &str = "usage: cargo xtask rel custody-check --workflows <dir>\n       \
     cargo xtask rel approvers-check --members <json>\n       \
     cargo xtask rel approval-record --approvals <json> --run <json> --ref <$GITHUB_REF> --tag <tag> --presign-digest <sha256:...> \
     --at <YYYY-MM-DDThh:mm:ssZ> --out <approval.json>";

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// The findings in one workflow. Works on lines: what it does not recognise as the right environment of
/// the job is a finding, never a guess.
pub fn check_workflow(name: &str, text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_jobs = false;
    // The job a line is in: its name, its indentation, that of its keys, and whether it is bound.
    let mut job: Option<(&str, usize, Option<usize>)> = None;
    let mut blocks: Vec<(String, bool, bool)> = Vec::new();
    let mut environment_at: Option<usize> = None;
    for raw in text.lines() {
        // GitHub fills in `${{ }}` before a shell or YAML sees a `#`, so a comment can carry a secret.
        let said = if raw.contains("${{") { raw } else { strip_comment(raw) };
        let compact: String = said.chars().filter(|c| !c.is_whitespace() && !matches!(c, '"' | '\'')).collect();
        let compact = compact.to_lowercase();
        if ALL_SECRETS.iter().any(|a| compact.contains(a)) {
            out.push(format!("CUSTODY-ALL-SECRETS {name}: {}", said.trim()));
        }
        let names_it = said.to_uppercase().contains(SECRET);
        let line = strip_comment(raw);
        if line.trim().is_empty() {
            if names_it {
                out.push(format!("CUSTODY-SECRET {name}: a comment names the secret in an expression"));
            }
            continue;
        }
        let (depth, trimmed) = (indent(line), line.trim());
        if line.contains('\t') && names_it {
            out.push(format!("CUSTODY-SECRET {name}: a line with a tab names the secret"));
            continue;
        }
        if depth == 0 {
            in_jobs = trimmed == "jobs:";
            job = None;
            environment_at = None;
        } else if in_jobs && job.is_none_or(|(_, at, _)| depth <= at) {
            job = Some((trimmed.trim_end_matches(':'), depth, None));
            blocks.push((trimmed.trim_end_matches(':').to_string(), false, false));
            environment_at = None;
        }
        let Some((_, at, keys)) = job.as_mut() else {
            if names_it {
                out.push(format!("CUSTODY-SECRET {name}: named outside the jobs"));
            }
            continue;
        };
        if depth > *at {
            let keys = *keys.get_or_insert(depth);
            let value = |key: &str| trimmed.strip_prefix(key).map(|v| v.trim().trim_matches(['"', '\'']));
            let bound = if depth == keys {
                environment_at = (trimmed == "environment:").then_some(keys);
                value("environment:") == Some(ENVIRONMENT)
            } else {
                environment_at.is_some_and(|e| depth > e) && value("name:") == Some(ENVIRONMENT)
            };
            if let Some(last) = blocks.last_mut() {
                last.1 |= bound;
                last.2 |= names_it;
            }
        } else if names_it {
            out.push(format!("CUSTODY-SECRET {name}: {trimmed}"));
        }
    }
    for (job, bound, names_it) in blocks {
        if names_it && !bound {
            out.push(format!("CUSTODY-SECRET {name}: job {job} names {SECRET} without environment {ENVIRONMENT}"));
        }
    }
    out
}

/// The findings in every workflow of a folder, sorted.
pub fn check_workflows(dir: &Path) -> Result<Vec<String>, String> {
    let io = |e: std::io::Error| format!("{}: {e}", dir.display());
    let (mut out, mut seen) = (Vec::new(), 0);
    for entry in std::fs::read_dir(dir).map_err(io)? {
        let name = entry.map_err(io)?.file_name().to_string_lossy().into_owned();
        if name.ends_with(".yml") || name.ends_with(".yaml") {
            seen += 1;
            let text = String::from_utf8(input::read(&dir.join(&name))?).map_err(|_| format!("{name}: not UTF-8"))?;
            out.extend(check_workflow(&name, &text));
        }
    }
    if seen == 0 {
        return Err(format!("{}: no workflow", dir.display()));
    }
    out.sort();
    Ok(out)
}

/// The findings in a member list of the GitHub API: `[{"login", "type"}, ...]`.
pub fn check_approvers(json: &[u8]) -> Result<Vec<String>, String> {
    let doc = parse_with_limits(json, input::MAX_INPUT_BYTES, 16).map_err(|e| format!("members: {}", e.code()))?;
    let CValue::Arr(rows) = doc else { return Err("members: not a list".into()) };
    if rows.is_empty() {
        return Ok(vec!["APPROVER-NONE nobody can approve a release".into()]);
    }
    let mut out = Vec::new();
    for row in &rows {
        let CValue::Obj(o) = row else { return Err("members: not a list of members".into()) };
        let get = |key: &str| match o.get(key) {
            Some(CValue::Str(s)) => Ok(s.as_str()),
            _ => Err(format!("members: a member has no `{key}`")),
        };
        let (login, kind) = (get("login")?, get("type")?);
        if kind != "User" || login.ends_with("[bot]") {
            out.push(format!("APPROVER-NOT-A-PERSON {login:?} is a {kind}"));
        }
    }
    out.sort();
    Ok(out)
}

/// What `approval.json` says beside the approver.
#[derive(Debug, Clone, Copy)]
pub struct Approved<'a> {
    /// `GITHUB_REF` of the run. A branch may have the name of a tag, and only this tells them apart.
    pub git_ref: &'a str,
    pub tag: &'a str,
    pub presign_digest: &'a str,
    pub at: &'a str,
}

/// A run of a workflow, from the answer of `GET /repos/{owner}/{repo}/actions/runs/{run_id}`: its ID, and
/// everybody who started it: who pushed the tag, and who ran it again. It has to be the run of `tag`.
fn run_of(json: &[u8], tag: &str) -> Result<(String, Vec<String>), String> {
    let doc = parse_with_limits(json, input::MAX_INPUT_BYTES, 32).map_err(|e| format!("run: {}", e.code()))?;
    let CValue::Obj(o) = doc else { return Err("run: not an object".into()) };
    let id = match o.get("id") {
        Some(CValue::Num(n)) if *n >= 1.0 && n.fract() == 0.0 && *n < 9.0e15 => format!("{n:.0}"),
        _ => return Err("run: no `id`".into()),
    };
    // For the push of a tag, GitHub gives its name here.
    if o.get("head_branch") != Some(&CValue::Str(tag.to_string())) {
        return Err(format!("run {id} is not of the tag {tag}"));
    }
    let mut started_by = Vec::new();
    for key in ["actor", "triggering_actor"] {
        match o.get(key) {
            Some(CValue::Obj(who)) => match who.get("login") {
                Some(CValue::Str(login)) if !login.trim().is_empty() => started_by.push(login.clone()),
                _ => return Err(format!("run: `{key}` has no login")),
            },
            _ => return Err(format!("run: no `{key}`")),
        }
    }
    started_by.dedup();
    Ok((id, started_by))
}

/// `approval.json` from the run and the answer of `GET .../actions/runs/{run_id}/approvals`: the last person
/// who approved [`ENVIRONMENT`], not one of those who started the run, and nobody rejected it.
pub fn approval_record(json: &[u8], run: &[u8], what: Approved<'_>) -> Result<Vec<u8>, String> {
    parse_tag(what.tag).map_err(|e| e.to_string())?;
    if what.git_ref.strip_prefix("refs/tags/") != Some(what.tag) {
        return Err(format!("{:?} is not the tag {}", what.git_ref, what.tag));
    }
    what.presign_digest.parse::<Digest>().map_err(|_| "the pre-sign digest is not sha256:<64 hex>".to_string())?;
    if !is_valid_time(what.at) {
        return Err("--at is not YYYY-MM-DDThh:mm:ssZ".into());
    }
    let (run_id, started_by) = run_of(run, what.tag)?;
    let doc = parse_with_limits(json, input::MAX_INPUT_BYTES, 32).map_err(|e| format!("approvals: {}", e.code()))?;
    let CValue::Arr(rows) = doc else { return Err("approvals: not a list".into()) };
    let field = |v: Option<&CValue>, key: &str| match v {
        Some(CValue::Obj(o)) => match o.get(key) {
            Some(CValue::Str(s)) => Some(s.clone()),
            _ => None,
        },
        _ => None,
    };
    let mut approver = None;
    for row in &rows {
        let CValue::Obj(o) = row else { return Err("approvals: not a list of approvals".into()) };
        let Some(CValue::Arr(environments)) = o.get("environments") else {
            return Err("approvals: an approval without environments".into());
        };
        if !environments.iter().any(|e| field(Some(e), "name").as_deref() == Some(ENVIRONMENT)) {
            continue;
        }
        if field(Some(row), "state").as_deref() != Some("approved") {
            return Err(format!("{ENVIRONMENT} was not approved"));
        }
        let login = field(o.get("user"), "login").ok_or("approvals: an approval without a user")?;
        if field(o.get("user"), "type").as_deref() != Some("User") || login.ends_with("[bot]") {
            return Err(format!("{login:?} is not a person"));
        }
        if started_by.iter().any(|s| s.eq_ignore_ascii_case(&login)) {
            return Err(format!("{login:?} started this release and approved it"));
        }
        // The digest is what the person approved, not what the caller says was approved.
        let comment = field(Some(row), "comment").unwrap_or_default();
        if !comment.split_whitespace().any(|w| w == what.presign_digest) {
            return Err(format!("{login:?} did not write the digest {} when approving", what.presign_digest));
        }
        approver = Some(login);
    }
    let approver = approver.ok_or_else(|| format!("nobody approved {ENVIRONMENT}"))?;
    let rows = [
        ("tag", what.tag),
        ("presign_digest", what.presign_digest),
        ("approver", &approver),
        ("approved_at", what.at),
        ("run_id", &run_id),
    ];
    let mut o: BTreeMap<String, CValue> =
        rows.into_iter().map(|(k, v)| (k.to_string(), CValue::Str(v.to_string()))).collect();
    o.insert("started_by".into(), CValue::Arr(started_by.into_iter().map(CValue::Str).collect()));
    let doc = CValue::Obj(o);
    to_canonical_bytes(&doc).map_err(|e| e.to_string())
}

fn record(args: &[&str]) -> Result<(), String> {
    let ["--approvals", json, "--run", run, "--ref", git_ref, "--tag", tag, "--presign-digest", presign_digest, "--at", at, "--out", out] =
        args
    else {
        return Err(USAGE.into());
    };
    let (json, run) = (input::read(Path::new(json))?, input::read(Path::new(run))?);
    let bytes = approval_record(&json, &run, Approved { git_ref, tag, presign_digest, at })?;
    std::fs::write(out, bytes).map_err(|e| format!("{out}: {e}"))
}

/// `rel approval-record`, `rel custody-check` and `rel approvers-check`; `args` begins with the subcommand.
pub fn cli(args: &[String]) -> ExitCode {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let found = match args.as_slice() {
        ["custody-check", "--workflows", dir] => check_workflows(Path::new(dir)),
        ["approvers-check", "--members", file] => input::read(Path::new(file)).and_then(|b| check_approvers(&b)),
        ["approval-record", rest @ ..] => record(rest).map(|()| Vec::new()),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match found {
        Err(e) => {
            eprintln!("CUSTODY-INPUT {e}");
            ExitCode::from(2)
        }
        Ok(findings) => {
            findings.iter().for_each(|f| eprintln!("{f}"));
            ExitCode::from(u8::from(!findings.is_empty()))
        }
    }
}
