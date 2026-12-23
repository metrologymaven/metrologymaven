//! Video publication gate and local HTML snippet generator (OUTR.CONTENT.VIDEO.PKG).
//! The checks share a report and bounded local file readers. No same-origin decision
//! depends on a network request, and the snippet only references fixed filenames.
use crate::cli_util::Args;
use crate::site::{
    build::escape,
    import::{hash_bytes, read_bounded},
};
use crate::video_encoded::{Compare, Compared, RECORD};
use crate::{content_check, qa::a11y::html, shot_check, video_captions, video_edl};
use fid_canon::CValue;
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

pub(crate) const TEXT_LIMIT: u64 = 2_000_000;
pub(crate) type Object = BTreeMap<String, CValue>;

pub(crate) fn string<'a>(obj: &'a Object, key: &str) -> Option<&'a str> {
    match obj.get(key)? {
        CValue::Str(s) => Some(s),
        _ => None,
    }
}

pub(crate) fn digest(s: &str) -> Option<Digest> {
    if s.len() == 64 {
        Digest::parse(&format!("sha256:{s}")).ok()
    } else {
        Digest::parse(s).ok()
    }
}

pub(crate) fn io_error(e: std::io::Error) -> String {
    format!("InputUnreadable: {e}")
}

/// Refuse links (including Windows junctions) before descending or opening files.
/// The repository is expected to stay unchanged for the duration of a check.
pub(crate) fn metadata(path: &Path) -> Result<Option<fs::Metadata>, String> {
    let meta = match path.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_error(e)),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(format!("InputUnreadable: reparse point {}", path.display()));
        }
    }
    if !meta.is_file() && !meta.is_dir() {
        return Err(format!("InputUnreadable: special file {}", path.display()));
    }
    Ok(Some(meta))
}

pub(crate) fn file(path: &Path) -> Result<bool, String> {
    Ok(metadata(path)?.is_some_and(|m| m.is_file()))
}

pub(crate) fn read(path: &Path, limit: u64) -> Result<String, String> {
    if !file(path)? {
        return Err(format!("InputUnreadable: {}", path.display()));
    }
    let data = read_bounded(path, limit).map_err(|e| format!("InputUnreadable: {e}"))?;
    String::from_utf8(data).map_err(|_| format!("InputUnreadable: {} is not UTF-8", path.display()))
}

/// Walk regular files only. Relative names in reports always use slash separators.
pub(crate) fn walk(root: &Path, mut visit: impl FnMut(&Path, &str) -> Result<(), String>) -> Result<(), String> {
    let mut pending = vec![root.to_path_buf()];
    let mut count = 0usize;
    while let Some(dir) = pending.pop() {
        for item in fs::read_dir(&dir).map_err(io_error)? {
            let path = item.map_err(io_error)?.path();
            count += 1;
            let relative = path.strip_prefix(root).ok().and_then(Path::to_str).ok_or("InputUnreadable: bad path")?;
            if count > 200_000 || relative.len() > 2048 || Path::new(relative).components().count() > 64 {
                return Err("InputUnreadable: directory limit".into());
            }
            let entry = metadata(&path)?.ok_or("InputUnreadable: missing entry")?;
            if entry.is_dir() {
                pending.push(path);
            } else {
                visit(&path, &relative.replace(std::path::MAIN_SEPARATOR, "/"))?;
            }
        }
    }
    Ok(())
}

/// File and one-based operation or cue number, followed by the stable finding code.
#[derive(Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Finding {
    file: String,
    at: Option<(&'static str, usize)>,
    code: &'static str,
}

impl Finding {
    pub(crate) fn new(file: &str, code: &'static str) -> Self {
        Self { file: file.into(), at: None, code }
    }
    pub(crate) fn at(mut self, kind: &'static str, index: usize) -> Self {
        self.at = Some((kind, index));
        self
    }
    fn json(&self) -> CValue {
        let mut fields = BTreeMap::from([
            ("file".into(), CValue::Str(self.file.clone())),
            ("code".into(), CValue::Str(self.code.into())),
        ]);
        if let Some((key, index)) = self.at {
            fields.insert(key.into(), CValue::Num(index as f64));
        }
        CValue::Obj(fields)
    }
}

fn report(mut findings: Vec<Finding>, compared: Option<Compared>, json: bool) -> Result<ExitCode, String> {
    findings.sort();
    findings.dedup();
    let mut out = std::io::stdout().lock();
    if json {
        let mut value = BTreeMap::from([
            ("findings".into(), CValue::Arr(findings.iter().map(Finding::json).collect())),
            ("ok".into(), CValue::Bool(findings.is_empty())),
        ]);
        if let Some(Compared { full, program }) = compared {
            value.insert("compared".into(), CValue::Str(if full { "full" } else { "reduced" }.into()));
            value.insert("compared_by".into(), CValue::Str(program.to_string()));
        }
        out.write_all(&content_check::canonical(&CValue::Obj(value))?).map_err(io_error)?;
    } else {
        for finding in &findings {
            let at = finding.at.map(|(k, n)| format!(" {k} {n}")).unwrap_or_default();
            writeln!(out, "{} {}{at}", finding.code, finding.file).map_err(io_error)?;
        }
        if let Some(Compared { full, program }) = compared {
            let what = if full {
                "every picture was compared with its whole frame"
            } else {
                "reduced check: every picture was compared with the small one in reference.png, which came with the \
                 video from the same person. That the comparison with the whole frames was made at recording is \
                 what encoding.json states. This check cannot repeat it"
            };
            writeln!(out, "{what} ({program})").map_err(io_error)?;
        }
        writeln!(out, "{} findings", findings.len()).map_err(io_error)?;
    }
    Ok(if findings.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

fn absolute(value: &str) -> bool {
    // WHATWG treats backslashes as separators for HTTP and ignores embedded tabs/newlines.
    // Reject unresolved character references in the authority/scheme as well.
    let value = value
        .trim_matches(|c: char| c <= ' ' || matches!(c, '\'' | '"'))
        .replace(['\t', '\n', '\r'], "")
        .replace('\\', "/");
    let prefix = value.split(['?', '#']).next().unwrap_or_default();
    value.starts_with("//")
        || url::Url::parse(&value).is_ok()
        || prefix.split('/').next().is_some_and(|part| part.contains(':') || part.contains('&'))
        || value.starts_with("/&")
}

fn remote_source(body: &str, markdown: bool) -> Result<bool, String> {
    let mut markup = String::new();
    if markdown {
        for event in pulldown_cmark::Parser::new(body) {
            use pulldown_cmark::{Event, Tag};
            match event {
                Event::Start(Tag::Image { dest_url, .. }) if absolute(&dest_url) => return Ok(true),
                Event::Html(s) | Event::InlineHtml(s) => markup.push_str(&s),
                _ => {}
            }
        }
    }
    let doc = html::parse(if markdown { &markup } else { body }).map_err(|e| format!("InputUnreadable: {e}"))?;
    for (_, tag) in doc.elements() {
        if ["src", "poster"].iter().any(|key| tag.attr(key).is_some_and(absolute))
            || tag.attr("srcset").is_some_and(|list| list.split(',').any(|s| absolute(s.trim())))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn source_key(key: &str) -> bool {
    matches!(
        key.trim().to_ascii_lowercase().replace('-', "_").as_str(),
        "media"
            | "track"
            | "poster"
            | "source"
            | "src"
            | "media_src"
            | "track_src"
            | "poster_src"
            | "media_url"
            | "poster_url"
            | "track_url"
    )
}

/// Inspect every renderable page in the package, including auxiliary Markdown and HTML.
fn check_sources(root: &Path, findings: &mut Vec<Finding>) -> Result<(), String> {
    let mut budget = 16 * TEXT_LIMIT;
    let mut has_track = false;
    walk(root, |path, name| {
        if name.starts_with("viewtrack/") && metadata(path)?.is_some_and(|m| m.len() > 0) {
            has_track = true;
        }
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
        if !matches!(ext.as_str(), "html" | "htm" | "md" | "markdown") {
            return Ok(());
        }
        let page = read(path, TEXT_LIMIT.min(budget))?;
        budget -= page.len() as u64;
        let mut body = page.as_str();
        let markdown = matches!(ext.as_str(), "md" | "markdown");
        if markdown {
            if let Ok((fields, rest)) = content_check::front(&page) {
                body = rest;
                if fields.iter().any(|(key, value)| {
                    key.split('.').any(source_key) && value.trim_matches(['[', ']']).split(',').any(absolute)
                }) {
                    findings.push(Finding::new(name, "off_origin_url"));
                }
            }
        }
        if remote_source(body, markdown)? {
            findings.push(Finding::new(name, "off_origin_url"));
        }
        Ok(())
    })?;
    if !has_track {
        findings.push(Finding::new("viewtrack", "file_missing"));
    }
    Ok(())
}

fn media(root: &Path) -> Result<Option<&'static str>, String> {
    for name in ["media.webm", "media.mp4"] {
        if metadata(&root.join(name))?.is_some_and(|m| m.is_file() && m.len() > 0) {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

/// Manifests can be relative to a collection's content root or to the package.
/// Only accept the collection prefix if it names this package's actual path.
fn journal_file(root: &Path, name: &str) -> Result<Option<std::path::PathBuf>, String> {
    if !content_check::relative(name) {
        return Ok(None);
    }
    let local = if let Some(s) = name.strip_prefix("journal/") {
        s
    } else {
        let Some((prefix, leaf)) = name.rsplit_once("/journal/") else { return Ok(None) };
        if !root.canonicalize().map_err(io_error)?.ends_with(prefix) {
            return Ok(None);
        }
        leaf
    };
    let mut path = root.join("journal");
    for p in local.split('/') {
        metadata(&path)?;
        path.push(p);
    }
    Ok(Some(path))
}

fn package(
    root: &Path,
    roster: &Path,
    author: &str,
    how: &Compare,
    findings: &mut Vec<Finding>,
) -> Result<Option<Compared>, String> {
    for name in ["video.md", "edit.toml", "captions.vtt", "transcript.txt", "caption-review.toml"] {
        if !file(&root.join(name))? {
            findings.push(Finding::new(name, "file_missing"));
        }
    }
    if media(root)?.is_none() {
        findings.push(Finding::new("media.webm or media.mp4", "file_missing"));
    }
    // A file that was encoded from frames has no segments; its cut is checked against its record.
    let encoded = file(&root.join(RECORD))?;
    for name in ["journal", "segments"].into_iter().filter(|name| !encoded || *name != "segments") {
        let path = root.join(name);
        if !metadata(&path)?.is_some_and(|m| m.is_dir())
            || fs::read_dir(&path).map_err(io_error)?.next().transpose().map_err(io_error)?.is_none()
        {
            findings.push(Finding::new(name, "file_missing"));
        }
    }
    check_sources(root, findings)?;
    let manifest = if file(&root.join("video.md"))? {
        let text = read(&root.join("video.md"), TEXT_LIMIT)?;
        match content_check::parse(&text) {
            Ok(m) => {
                if m.kind != "video" {
                    findings.push(Finding::new("video.md", "bad_field"));
                }
                Some(m)
            }
            Err(_) => {
                findings.push(Finding::new("video.md", "bad_field"));
                None
            }
        }
    } else {
        None
    };
    let name = manifest.as_ref().map_or("journal/entries.jsonl", |m| m.journal.as_str());
    let mut journal = None;
    if let Some(path) = journal_file(root, name)? {
        if file(&path)? {
            let text = read(&path, video_edl::JOURNAL_LIMIT)?;
            if manifest.as_ref().is_some_and(|m| m.journal_sha256 != hash_bytes(text.as_bytes()).hex()) {
                findings.push(Finding::new(name, "journal_digest_mismatch"));
            }
            journal = Some(text);
        } else {
            findings.push(Finding::new(name, "file_missing"));
        }
    } else {
        findings.push(Finding::new("video.md", "path_escape"));
    }
    let mut compared = None;
    let length = if file(&root.join("edit.toml"))? {
        let edits = video_edl::parse(root, findings)?;
        compared = video_edl::verify(root, &edits, journal.as_deref(), how, findings)?;
        Some(edits.duration_ns)
    } else {
        None
    };
    if file(&root.join("captions.vtt"))? && file(&root.join("transcript.txt"))? {
        video_captions::check(root, length, roster, author, findings)?;
    }
    Ok(compared)
}

fn marker(root: &Path, status: &Path) -> Result<Option<String>, String> {
    let text = read(status, TEXT_LIMIT)?;
    let target = root.canonicalize().map_err(io_error)?.join("video.md");
    let Ok(CValue::Obj(obj)) = fid_canon::parse(text.as_bytes()) else { return Err("StatusParse".into()) };
    let Some(CValue::Arr(items)) = obj.get("items") else { return Err("StatusParse".into()) };
    let mut found = None;
    for item in items {
        let CValue::Obj(item) = item else { return Err("StatusParse".into()) };
        let name = string(item, "file").ok_or("StatusParse")?;
        if !content_check::relative(name) {
            return Err("StatusParse".into());
        }
        if !target.ends_with(name) {
            continue;
        }
        if found.is_some() || string(item, "kind").is_some_and(|k| k != "video") {
            return Err("StatusParse: ambiguous video".into());
        }
        found = Some(match string(item, "state") {
            Some("current") => None,
            Some("outdated") => {
                Some(escape(string(item, "marker").filter(|s| !s.trim().is_empty()).ok_or("StatusParse")?))
            }
            _ => return Err("StatusParse".into()),
        });
    }
    found.ok_or_else(|| "StatusParse: no entry for package".into())
}

fn embed(root: &Path, status: &Path, out: &Path) -> Result<(), String> {
    let source = media(root)?.ok_or("InputUnreadable: missing media")?;
    for name in ["captions.vtt", "transcript.txt"] {
        if !file(&root.join(name))? {
            return Err(format!("InputUnreadable: {name}"));
        }
    }
    let warning = marker(root, status)?.map(|text| format!("  <p class=\"outdated\">{text}</p>\n")).unwrap_or_default();
    let snippet = format!(
        r#"<figure>
  <video controls preload="metadata">
    <source src="./{source}">
    <track kind="captions" default src="./captions.vtt" srclang="en" label="English">
  </video>
  <a href="./transcript.txt">Read the transcript</a>
{warning}</figure>
"#
    );
    content_check::atomic(out, snippet.as_bytes())
}

fn run(cmd: &str, args: &[String]) -> Result<ExitCode, String> {
    let keys: &[&str] = match cmd {
        "video-edl" => &["--package", "--frames", "--compare", "--decoder", "--timeout"],
        "video-captions" => &["--package", "--roster", "--author"],
        "video-package" => &["--package", "--roster", "--author", "--frames", "--compare", "--decoder", "--timeout"],
        "shot-check" => &["--root"],
        "video-embed" => &["--package", "--status", "--out"],
        _ => return Err(format!("unknown command {cmd}")),
    };
    let args = Args::parse(args, keys, if cmd == "video-embed" { &[] } else { &["--json"] }, &[])?;
    let root = Path::new(args.required(if cmd == "shot-check" { "--root" } else { "--package" })?);
    if !metadata(root)?.is_some_and(|m| m.is_dir()) {
        return Err(format!("InputUnreadable: {}", root.display()));
    }
    let seconds = args.get("--timeout").unwrap_or("3600").parse::<u32>().ok().filter(|s| *s > 0);
    let how = Compare {
        frames: args.get("--frames").map(Into::into),
        program: args.get("--compare").map(Into::into),
        decoder: args.get("--decoder").map(Into::into),
        timeout: Duration::from_secs(seconds.ok_or("invalid timeout")?.into()),
    };
    let mut findings = Vec::new();
    let mut compared = None;
    match cmd {
        "shot-check" => shot_check::check(root, &mut findings)?,
        "video-embed" => {
            embed(root, Path::new(args.required("--status")?), Path::new(args.required("--out")?))?;
            return Ok(ExitCode::SUCCESS);
        }
        "video-edl" => {
            let edits = video_edl::parse(root, &mut findings)?;
            let manifest = root.join("video.md");
            let name = if file(&manifest)? {
                let text = read(&manifest, TEXT_LIMIT)?;
                let (fields, _) = content_check::front(&text)?;
                fields.get("journal").cloned().ok_or("InputUnreadable: journal")?
            } else {
                "journal/entries.jsonl".into()
            };
            let path = journal_file(root, &name)?.ok_or("InputUnreadable: path_escape")?;
            let journal = read(&path, video_edl::JOURNAL_LIMIT)?;
            compared = video_edl::verify(root, &edits, Some(&journal), &how, &mut findings)?;
        }
        _ => {
            let roster = Path::new(args.required("--roster")?);
            let author = args.required("--author")?.trim();
            if author.is_empty() {
                return Err("missing author".into());
            }
            if cmd == "video-package" {
                compared = package(root, roster, author, &how, &mut findings)?;
            } else {
                let edits = video_edl::parse(root, &mut findings)?;
                video_captions::check(root, Some(edits.duration_ns), roster, author, &mut findings)?;
            }
        }
    }
    report(findings, compared, args.flag("--json"))
}

/// Dispatch the five media commands with their command name removed from args.
pub fn cli(cmd: &str, args: &[String]) -> ExitCode {
    match run(cmd, args) {
        Ok(status) => status,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "{cmd}: {error}");
            ExitCode::from(2)
        }
    }
}
