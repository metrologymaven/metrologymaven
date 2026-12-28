//! ECO.APPS.MANIFEST.EXPORT. Read the same validation catalogues as `check`
//! alongside the given registry. Hash the exact bytes that passed validation.

use crate::catalogue::{read_bounded, MAX_APPS_BYTES};
use crate::{load_manifest_bytes, read_app_ids, sort_findings, Catalogues, Finding, Gap, LoadedManifest, RegistryView};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_types::CommandId;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

const NAME: &str = "apps-status.json";
// Bound the expansion when many apps enable all registry namespaces.
const MAX_COMMAND_REFS: usize = 250_000;
const MAX_ENTRIES: usize = 16_384;
const MAX_MANIFESTS: usize = 512;
const MAX_INPUT_BYTES: usize = 32 * 1024 * 1024;
const MAX_ID_BYTES: usize = 16 * 1024 * 1024;
const MAX_FINDINGS: usize = 4096;
const MAX_DIAGNOSTIC_BYTES: usize = 1024 * 1024;

fn charge(left: &mut usize, count: usize, field: &str) -> Result<(), Error> {
    *left = left.checked_sub(count).ok_or_else(|| invalid(field, "limit_exceeded"))?;
    Ok(())
}

#[derive(Default)]
struct Diagnostics {
    entries: Vec<Finding>,
    bytes: usize,
}

impl Diagnostics {
    fn add(&mut self, finding: Finding) -> Result<(), Error> {
        self.bytes = self.bytes.saturating_add(finding.name.len()).saturating_add(finding.detail.len());
        if self.entries.len() >= MAX_FINDINGS || self.bytes > MAX_DIAGNOSTIC_BYTES {
            return Err(invalid("diagnostics", "limit_exceeded"));
        }
        self.entries.push(finding);
        Ok(())
    }
}

enum Error {
    Invalid(Vec<Finding>),
    Io,
}

fn invalid(name: &str, why: &str) -> Error {
    Error::Invalid(vec![Finding::new("EXPORT-INVALID", name, why)])
}

fn object<const N: usize>(fields: [(&str, CValue); N]) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn sha(bytes: &[u8]) -> CValue {
    CValue::Str(digest_bytes(bytes).to_string())
}

fn input(path: &Path, limit: usize) -> Result<Vec<u8>, Error> {
    let meta = fs::symlink_metadata(path).map_err(|_| Error::Io)?;
    if !meta.is_file() {
        return Err(Error::Io);
    }
    read_bounded(path, limit).map_err(|why| match why {
        "too_large" => invalid("input", why),
        _ => Error::Io,
    })
}

/// Support both a flat set of TOML files and app directories with an app.toml.
/// Identity always comes from the validated manifest, never its file name.
fn manifests(root: &Path) -> Result<Vec<PathBuf>, Error> {
    if !fs::symlink_metadata(root).map_err(|_| Error::Io)?.is_dir() {
        return Err(Error::Io);
    }
    let mut paths = Vec::new();
    let mut entries = MAX_ENTRIES;
    let mut candidates = MAX_MANIFESTS;
    for entry in fs::read_dir(root).map_err(|_| Error::Io)? {
        charge(&mut entries, 1, "entries")?;
        let entry = entry.map_err(|_| Error::Io)?;
        let kind = entry.file_type().map_err(|_| Error::Io)?;
        let path = entry.path();
        if kind.is_symlink() {
            return Err(Error::Io);
        }
        if kind.is_dir() {
            // Inspect real names so case-sensitive and case-insensitive volumes
            // discover the same files. Never follow a nested link.
            for child in fs::read_dir(&path).map_err(|_| Error::Io)? {
                charge(&mut entries, 1, "entries")?;
                let child = child.map_err(|_| Error::Io)?;
                if child.file_name().eq_ignore_ascii_case("app.toml") {
                    if !child.file_type().map_err(|_| Error::Io)?.is_file() {
                        return Err(Error::Io);
                    }
                    charge(&mut candidates, 1, "manifests")?;
                    paths.push(child.path());
                }
            }
        } else if path.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("toml")) {
            if !kind.is_file() {
                return Err(Error::Io);
            }
            charge(&mut candidates, 1, "manifests")?;
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

fn gap(g: &Gap) -> CValue {
    match g {
        Gap::Seed(seed) => object([("seed", text(seed))]),
        Gap::Text { text: value, node } => object([("text", text(value)), ("node", text(node))]),
    }
}

fn app_row(
    loaded: &LoadedManifest,
    registry: &RegistryView,
    digests: &BTreeMap<CommandId, String>,
) -> Result<CValue, Error> {
    let m = loaded.manifest();
    let mut commands = Vec::new();
    for id in loaded.effective_commands() {
        let missing = || invalid("registry", "missing_definition");
        let class = registry.commands().get(id).ok_or_else(missing)?;
        let digest = digests.get(id).ok_or_else(missing)?;
        commands.push(object([
            ("id", text(id.as_str())),
            ("definition_digest", text(digest)),
            ("side_effect", text(class.as_str())),
        ]));
    }
    Ok(object([
        ("id", text(&m.id)),
        ("manifest", CValue::Bool(true)),
        ("status", text(m.status.as_str())),
        ("status_scope", m.status_scope.as_deref().map_or(CValue::Null, text)),
        ("known_gaps", CValue::Arr(m.known_gaps.iter().map(gap).collect())),
        ("namespaces", CValue::Arr(m.namespaces.iter().map(|s| text(s)).collect())),
        ("commands", CValue::Arr(commands)),
        ("branding_placeholder", CValue::Bool(m.branding.internal)),
    ]))
}

fn build(root: &Path, apps: &Path, registry: &Path) -> Result<Vec<u8>, Error> {
    let list = input(apps, MAX_APPS_BYTES)?;
    let reg = input(registry, fid_registry::MAX_MANIFEST_BYTES)?;
    let (view, digests) = RegistryView::read_definitions(&reg).map_err(|e| invalid("registry", e))?;
    let ids = read_app_ids(&list).map_err(|e| invalid("apps", e))?;
    let dir = registry.parent().ok_or(Error::Io)?;
    let catalogues = Catalogues::with_inputs(dir, None, Ok(view), Ok(ids)).map_err(Error::Invalid)?;
    let mut hashes = BTreeMap::new();
    let mut rows = BTreeMap::new();
    let mut findings = Diagnostics::default();
    let mut input_bytes = MAX_INPUT_BYTES;
    let mut id_bytes = MAX_ID_BYTES;
    let mut remaining = MAX_COMMAND_REFS;
    for path in manifests(root)? {
        let bytes = match input(&path, crate::MAX_MANIFEST_BYTES) {
            Ok(bytes) => bytes,
            Err(Error::Invalid(_)) => {
                charge(&mut input_bytes, crate::MAX_MANIFEST_BYTES + 1, "manifests")?;
                findings.add(Finding::new(crate::code::IO, "manifest", "too_large"))?;
                continue;
            }
            Err(Error::Io) => return Err(Error::Io),
        };
        charge(&mut input_bytes, bytes.len(), "manifests")?;
        match load_manifest_bytes(&bytes, &catalogues) {
            Ok(loaded) => {
                let id = &loaded.manifest().id;
                if hashes.insert(id.clone(), sha(&bytes)).is_some() {
                    findings.add(Finding::new(crate::code::APP_ID, id, "duplicate"))?;
                    continue;
                }
                remaining = remaining
                    .checked_sub(loaded.effective_commands().len())
                    .ok_or_else(|| invalid("commands", "too_many"))?;
                for command in loaded.effective_commands() {
                    charge(&mut id_bytes, command.as_str().len(), "commands")?;
                }
                rows.insert(id.clone(), app_row(&loaded, &catalogues.registry, &digests)?);
            }
            Err(errors) => {
                for error in errors {
                    findings.add(error)?;
                }
            }
        }
    }
    if !findings.entries.is_empty() {
        return Err(Error::Invalid(sort_findings(findings.entries)));
    }
    let apps = catalogues
        .apps
        .iter()
        .map(|id| rows.remove(id).unwrap_or_else(|| object([("id", text(id)), ("manifest", CValue::Bool(false))])));
    let inputs =
        object([("apps_toml", sha(&list)), ("registry_manifest", sha(&reg)), ("manifests", CValue::Obj(hashes))]);
    let header = object([
        ("generator", text("fid-app-manifest export-status")),
        ("version", text(env!("CARGO_PKG_VERSION"))),
        ("inputs", inputs),
    ]);
    to_canonical_bytes(&object([("header", header), ("apps", CValue::Arr(apps.collect()))]))
        .map_err(|_| invalid("status", "encoding"))
}

/// Stage beside the destination. Drop the handle before replacing on Windows.
fn publish(dir: &Path, bytes: &[u8]) -> Result<(), Error> {
    fs::create_dir_all(dir).map_err(|_| Error::Io)?;
    let to = dir.join(NAME);
    let tmp = dir.join(format!(".{NAME}.{}.tmp", std::process::id()));
    let mut file = OpenOptions::new().create_new(true).write(true).open(&tmp).map_err(|_| Error::Io)?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if result.and_then(|()| fs::rename(&tmp, to)).is_err() {
        let _ = fs::remove_file(&tmp);
        return Err(Error::Io);
    }
    Ok(())
}

pub(crate) fn run(args: &[String]) -> (i32, String, String) {
    let usage = || (2, String::new(), crate::cli::USAGE.to_owned());
    if args.len() != 8 {
        return usage();
    }
    let mut paths = BTreeMap::new();
    for pair in args.chunks_exact(2) {
        let [flag, path] = pair else { return usage() };
        if path.is_empty() || paths.insert(flag.as_str(), Path::new(path)).is_some() {
            return usage();
        }
    }
    let [Some(root), Some(apps), Some(reg), Some(out)] =
        ["--manifests", "--apps", "--registry-manifest", "--out"].map(|key| paths.get(key).copied())
    else {
        return usage();
    };
    match build(root, apps, reg).and_then(|bytes| publish(out, &bytes)) {
        Ok(()) => (0, String::new(), String::new()),
        Err(Error::Io) => (2, String::new(), "EXPORT-IO\n".into()),
        Err(Error::Invalid(findings)) => {
            let mut out = String::from("EXPORT-INVALID\n");
            for finding in findings {
                out.push_str(&finding.to_string());
                out.push('\n');
            }
            (1, out, String::new())
        }
    }
}
