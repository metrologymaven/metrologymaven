//! Check tutorial coverage and run ordered examples on a disposable project (OUTR.CONTENT.TUT.CHECK).
use crate::{cli_util::Args, content_check::*, content_replay::process, normalise::normalise, site::build};
use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

pub(crate) fn apps(path: &Path) -> Result<BTreeSet<String>, String> {
    let table = build::read(path)?.parse::<toml::Table>().map_err(|e| e.to_string())?;
    let mut ids = BTreeSet::new();
    for app in table.get("app").and_then(toml::Value::as_array).ok_or("missing [[app]]")? {
        let id = app.get("id").and_then(toml::Value::as_str).filter(|s| !s.is_empty()).ok_or("missing app id")?;
        if !ids.insert(id.to_owned()) {
            return Err(format!("duplicate app {id}"));
        }
    }
    Ok(ids)
}
pub(crate) struct Runner {
    fid: PathBuf,
    examples: PathBuf,
}
impl Runner {
    pub(crate) fn new(a: &Args) -> Result<Option<Self>, String> {
        if !a.flag("--run") {
            return Ok(None);
        }
        let fid = Path::new(a.required("--fid")?).canonicalize().map_err(|e| e.to_string())?;
        let examples = PathBuf::from(a.required("--examples")?);
        if !fid.is_file() || !examples.is_dir() {
            return Err("missing fid or examples".into());
        }
        Ok(Some(Self { fid, examples }))
    }
    pub(crate) fn check(&self, file: &str, text: &str, fields: &Fields, list: &mut Issues) -> Result<(), String> {
        let steps = steps(text);
        if steps.is_empty() {
            return Ok(());
        }
        let Some(id) = fields.get("example_project").filter(|s| identifier(s)) else {
            issue(list, file, 1, "missing_field", "example_project");
            return Ok(());
        };
        let project = inside(&self.examples, id).filter(|p| p.is_dir()).ok_or("missing example project")?;
        let scratch = tempfile::tempdir().map_err(|e| e.to_string())?;
        for name in build::files(&project)? {
            let dest = scratch.path().join(&name);
            if let Some(dir) = dest.parent() {
                fs::create_dir_all(dir).map_err(|e| e.to_string())?
            }
            fs::copy(project.join(name), dest).map_err(|e| e.to_string())?;
        }
        for step in steps {
            let run = || -> Option<String> {
                let command = step.command.trim();
                if command.contains(['\n', '\r', '|', ';', '&', '>', '<', '\u{60}', '$']) {
                    return None;
                }
                let parts = shlex::split(command)?;
                let (bin, args) = parts.split_first()?;
                if bin != "fid"
                    || args.iter().any(|s| {
                        s.contains(['\\', ':'])
                            || s.split('=').any(|p| p.starts_with('/'))
                            || s.split(['=', '/']).any(|p| p == "..")
                    })
                {
                    return None;
                }
                let mut child = Command::new(&self.fid);
                child.args(args).current_dir(scratch.path());
                String::from_utf8(process(&mut child, Duration::from_secs(120), 5_000_000).ok()?).ok()
            };
            match run() {
                None => issue(list, file, step.line, "step_failed", ""),
                Some(actual) => {
                    if let Some(expected) = step.expected {
                        let clean = |s: &str| normalise(s.replace("\r\n", "\n").trim_end_matches('\n'));
                        if clean(&expected) != clean(&actual) {
                            issue(list, file, step.line, "output_mismatch", "")
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
struct Step {
    line: usize,
    command: String,
    expected: Option<String>,
}
fn steps(text: &str) -> Vec<Step> {
    let mut result: Vec<Step> = vec![];
    let mut pending = false;
    let mut iter = Parser::new(text).into_offset_iter();
    let mut line = 1;
    let mut offset = 0;
    while let Some((event, span)) = iter.next() {
        let Event::Start(Tag::CodeBlock(kind)) = event else { continue };
        line += text.get(offset..span.start).unwrap_or_default().bytes().filter(|&b| b == b'\n').count();
        offset = span.start;
        let mut content = String::new();
        for (event, _) in iter.by_ref() {
            match event {
                Event::End(TagEnd::CodeBlock) => break,
                Event::Text(value) => content.push_str(&value),
                _ => (),
            }
        }
        let tag = match kind {
            CodeBlockKind::Fenced(ref s) => s.trim(),
            _ => "",
        };
        if tag == "sh step" {
            result.push(Step { line, command: content, expected: None })
        } else if tag == "text expected" && pending {
            if let Some(last) = result.last_mut() {
                last.expected = Some(content)
            }
        }
        pending = tag == "sh step";
    }
    result
}
pub(crate) fn execute(args: &[String]) -> Result<u8, String> {
    let a = Args::parse(args, &["--root", "--apps", "--app-status", "--fid", "--examples"], &["--run", "--json"], &[])?;
    let root = Path::new(a.required("--root")?);
    let ids = apps(Path::new(a.required("--apps")?))?;
    let status = json(Path::new(a.required("--app-status")?))?;
    let mut statuses = BTreeMap::new();
    for row in array(&status, "apps")? {
        let id = attr(row, "id").ok_or("missing id")?;
        if statuses.insert(id, attr(row, "status").ok_or("missing status")?).is_some() {
            return Err("duplicate app status".into());
        }
    }
    let runner = Runner::new(&a)?;
    let mut list = vec![];
    let mut core = false;
    let mut covered = BTreeSet::new();
    for file in build::files(root)?.into_iter().filter(|s| s.ends_with(".md")) {
        let text = build::read(&root.join(&file))?;
        let m = match parse(&text) {
            Ok(m) => m,
            Err(e) => {
                issue(&mut list, &file, 1, "manifest_invalid", &e);
                continue;
            }
        };
        if m.kind != "tutorial" {
            continue;
        }
        let fields = &m.fields;
        if let Some(id) = fields.get("app") {
            covered.insert(id.clone());
            if id == "core" {
                let topics = fields
                    .get("topics")
                    .map_or("", String::as_str)
                    .trim_matches(['[', ']'])
                    .split(',')
                    .map(|s| s.trim().trim_matches(['"', '\'']))
                    .collect::<BTreeSet<_>>();
                core |= ["cli", "journal", "replay", "verify"].iter().all(|s| topics.contains(s))
            }
        } else {
            issue(&mut list, &file, 1, "missing_field", "app")
        }
        for key in
            ["duration_min", "prerequisites.release", "prerequisites.example_project", "prerequisites.hardware_profile"]
        {
            if !fields
                .get(key)
                .is_some_and(|s| !s.is_empty() && (key != "duration_min" || s.parse::<u32>().is_ok_and(|n| n > 0)))
            {
                issue(&mut list, &file, 1, "missing_field", key)
            }
        }
        if let Some(r) = &runner {
            r.check(&file, &text, fields, &mut list)?
        }
    }
    for id in ids {
        let state = statuses.get(id.as_str()).ok_or_else(|| format!("missing app status {id}"))?;
        if matches!(*state, "alpha" | "beta" | "stable") && !covered.contains(&id) {
            issue(&mut list, "", 0, "app_without_tutorial", &id)
        }
    }
    if !core {
        issue(&mut list, "", 0, "core_walkthrough_missing", "core")
    }
    findings(list, a.flag("--json"), false)
}
