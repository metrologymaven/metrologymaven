//! Content manifests, journal provenance and editorial findings (OUTR.CONTENT.PUB).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::unreachable
)]
use crate::{
    cli_util::{lint_with, Args},
    site::{build, import},
};
use fid_canon::CValue as V;
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};

pub type Fields = BTreeMap<String, String>;
pub struct Manifest {
    pub kind: String,
    pub example_project: String,
    pub journal: String,
    pub journal_sha256: String,
    pub verified_release: String,
    pub fields: Fields,
    pub body: String,
}

pub(crate) fn release(s: &str) -> bool {
    s.strip_prefix('v').is_some_and(|v| semver::Version::parse(v).is_ok()) && s.len() <= 128
}
pub(crate) fn identifier(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}
pub(crate) fn relative(s: &str) -> bool {
    s.len() <= 4096
        && !s.contains(['\\', ':'])
        && !s.chars().any(char::is_control)
        && s.split('/').all(|c| !matches!(c, "" | "." | "..") && !c.ends_with(['.', ' ']))
}
pub(crate) fn inside(root: &Path, s: &str) -> Option<PathBuf> {
    if !relative(s) {
        return None;
    }
    let name = root.join(s).canonicalize().ok()?;
    name.starts_with(root.canonicalize().ok()?).then_some(name)
}

/// Bounded scalar front matter with one level of mappings and inline or block lists.
/// Keys such as prerequisites.release can also be written using dotted notation.
pub(crate) fn front(text: &str) -> Result<(Fields, &str), String> {
    let mut lines = text.split_inclusive('\n');
    if lines.next().map(str::trim_end) != Some("---") {
        return Err("no_manifest".into());
    }
    let mut map = Fields::new();
    let mut parent = "";
    let mut offset = 0;
    for (n, line) in text.split_inclusive('\n').enumerate() {
        offset += line.len();
        if n == 0 {
            continue;
        }
        if offset > 65536 || n > 512 {
            return Err("manifest too large".into());
        }
        let raw = line.trim_end();
        if raw == "---" {
            return Ok((map, text.get(offset..).unwrap_or_default()));
        }
        if raw.is_empty() || raw.trim_start().starts_with('#') {
            continue;
        }
        let nested = raw.starts_with(' ');
        let raw = raw.trim_start();
        if let Some(item) = raw.strip_prefix("- ") {
            let v = map.get_mut(parent).ok_or("unexpected list")?;
            if !v.is_empty() {
                v.push(',')
            }
            v.push_str(item.trim());
            continue;
        }
        let (key, value) = raw.split_once(':').ok_or("invalid front matter")?;
        if key.is_empty() || !key.bytes().all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c)) {
            return Err("invalid field".into());
        }
        let value = value.trim();
        let full = if nested {
            if parent.is_empty() {
                return Err("unexpected child".into());
            }
            format!("{parent}.{key}")
        } else {
            parent = if value.is_empty() { key } else { "" };
            key.to_owned()
        };
        let scalar = if value.starts_with(['"', '\'']) {
            let q = value.chars().next().ok_or("missing quote")?;
            value.strip_prefix(q).and_then(|t| t.strip_suffix(q)).ok_or("unclosed quote")?
        } else {
            value
        };
        if map.insert(full, scalar.to_owned()).is_some() {
            return Err("duplicate field".into());
        }
    }
    Err("no_manifest".into())
}

fn errors(fields: &Fields) -> Vec<(&'static str, &'static str)> {
    let mut errors = vec![];
    for key in ["kind", "example_project", "journal", "journal_sha256", "verified_release"] {
        let Some(s) = fields.get(key).filter(|v| !v.is_empty()) else {
            errors.push(("missing_field", key));
            continue;
        };
        let ok = match key {
            "kind" => matches!(s.as_str(), "tutorial" | "migration" | "video"),
            "example_project" => identifier(s),
            "journal" => relative(s),
            "journal_sha256" => s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            _ => release(s),
        };
        if !ok {
            errors.push((if key == "journal" { "path_escape" } else { "bad_field" }, key))
        }
    }
    errors
}
pub fn parse(text: &str) -> Result<Manifest, String> {
    let (fields, body) = front(text)?;
    if let Some((code, key)) = errors(&fields).first() {
        return Err(format!("{code} {key}"));
    }
    let get = |k: &str| fields.get(k).cloned().unwrap_or_default();
    Ok(Manifest {
        kind: get("kind"),
        example_project: get("example_project"),
        journal: get("journal"),
        journal_sha256: get("journal_sha256"),
        verified_release: get("verified_release"),
        fields,
        body: body.into(),
    })
}

pub(crate) fn journal(root: &Path, name: &str, digest: &str) -> Result<PathBuf, &'static str> {
    if !relative(name) {
        return Err("path_escape");
    }
    if !root.join(name).exists() {
        return Err("journal_missing");
    }
    let path = inside(root, name).ok_or("path_escape")?;
    let meta = path.metadata().map_err(|_| "journal_missing")?;
    if !meta.is_file() {
        return Err("journal_missing");
    }
    if meta.len() > 1_000_000_000 {
        return Err("journal_too_large");
    }
    let actual = import::hash_file(&path).map_err(|_| "journal_missing")?.to_string();
    if actual.trim_start_matches("sha256:") != digest {
        return Err("journal_digest_mismatch");
    }
    Ok(path)
}
pub(crate) fn json(path: &Path) -> Result<V, String> {
    let bytes = import::read_bounded(path, 100_000_000).map_err(|e| e.to_string())?;
    fid_canon::parse_with_limits(&bytes, 100_000_000, 64).map_err(|e| e.to_string())
}
pub(crate) fn attr<'a>(v: &'a V, k: &str) -> Option<&'a str> {
    let V::Obj(o) = v else { return None };
    if let V::Str(s) = o.get(k)? {
        Some(s)
    } else {
        None
    }
}
pub(crate) fn array<'a>(v: &'a V, k: &str) -> Result<&'a [V], String> {
    if let V::Obj(o) = v {
        if let Some(V::Arr(rows)) = o.get(k) {
            return Ok(rows);
        }
    }
    Err(format!("missing array {k}"))
}
pub(crate) fn obj<const N: usize>(items: [(&str, V); N]) -> V {
    V::Obj(items.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
pub(crate) fn canonical(v: &V) -> Result<Vec<u8>, String> {
    fid_canon::to_canonical_bytes(v).map_err(|e| e.to_string())
}
pub(crate) fn atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let dir = path.parent().filter(|s| !s.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut f = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    f.write_all(data).map_err(|e| e.to_string())?;
    if let Ok(meta) = fs::metadata(path) {
        f.as_file().set_permissions(meta.permissions()).map_err(|e| e.to_string())?
    }
    f.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
pub(crate) type Issues = Vec<(String, usize, String, String)>;
pub(crate) fn issue(list: &mut Issues, file: &str, line: usize, code: &str, field: &str) {
    list.push((file.into(), line, code.into(), field.into()))
}
pub(crate) fn claims(list: &mut Issues, file: &str, text: &str, rules: &fid_vocab::RuleSet) -> Result<(), String> {
    for f in lint_with(file, text, rules)?.findings {
        if f.severity == fid_vocab::Severity::Error {
            issue(list, file, f.line as usize, &f.rule, "")
        }
    }
    Ok(())
}
pub(crate) fn findings(mut list: Issues, json: bool, by_field: bool) -> Result<u8, String> {
    list.sort();
    if by_field {
        list.sort_by(|a, b| (&a.0, &a.3).cmp(&(&b.0, &b.3)))
    }
    let code = u8::from(!list.is_empty());
    if json {
        let rows = list
            .into_iter()
            .map(|(f, l, c, key)| {
                obj([("file", V::Str(f)), ("line", V::Num(l as f64)), ("code", V::Str(c)), ("field", V::Str(key))])
            })
            .collect();
        emit(&canonical(&obj([("findings", V::Arr(rows))]))?)?;
    } else {
        for (f, l, c, k) in list {
            println!("{f}:{l} {c} {k}")
        }
    }
    Ok(code)
}
pub(crate) fn emit(data: &[u8]) -> Result<(), String> {
    std::io::stdout().lock().write_all(data).map_err(|e| e.to_string())
}
fn check(args: &[String]) -> Result<u8, String> {
    let a = Args::parse(args, &["--root", "--rules"], &["--json"], &["--bench-prefix"])?;
    let root = Path::new(a.required("--root")?);
    let prefixes = a.all("--bench-prefix").into_iter().map(String::from).collect::<Vec<_>>();
    let rules =
        fid_vocab::claims::load_rules(Path::new(a.required("--rules")?), &prefixes).map_err(|e| e.to_string())?;
    let mut list = vec![];
    for file in build::files(root)?.into_iter().filter(|n| n.ends_with(".md")) {
        let text = fid_vocab::claims::read_input(&root.join(&file)).map_err(|e| e.to_string())?;
        match front(&text) {
            Err(e) => {
                issue(&mut list, &file, 1, if e == "no_manifest" { "no_manifest" } else { "bad_field" }, "manifest")
            }
            Ok((map, _)) => {
                let bad = errors(&map);
                let valid = !bad.iter().any(|(_, k)| k.starts_with("journal"));
                for (c, k) in bad {
                    issue(&mut list, &file, 1, c, k)
                }
                if valid {
                    if let (Some(name), Some(hash)) = (map.get("journal"), map.get("journal_sha256")) {
                        if let Err(c) = journal(root, name, hash) {
                            issue(&mut list, &file, 1, c, name)
                        }
                    }
                }
            }
        }
        claims(&mut list, &file, &text, &rules)?;
    }
    findings(list, a.flag("--json"), true)
}
pub fn cli(cmd: &str, args: &[String]) -> ExitCode {
    let result = match cmd {
        "content-check" => check(args),
        "content-replay" => crate::content_replay::execute(args),
        "content-status" => crate::content_status::execute(args),
        "tut-check" => crate::tut_check::execute(args),
        "book-check" => crate::book_check::execute(args),
        _ => Err("unknown content command".into()),
    };
    match result {
        Ok(n) => ExitCode::from(n),
        Err(e) => {
            eprintln!("{cmd}: {e}");
            ExitCode::from(2)
        }
    }
}
