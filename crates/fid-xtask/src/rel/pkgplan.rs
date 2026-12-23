//! ECO.REL.PKG.PLAN. The SBOM reader consumes the same version, artefacts,
//! target triples and binary-only contents. Ancillary files are separate assets.
//! One primary file per package is planned here. The OS builders own variants.
//! Build results are one JSON object per file with os, arch, package and status.

mod builds;
pub(super) mod matrix;

use crate::plat_matrix_tiers::Tier;
use crate::rel::version::parse_version;
use fid_canon::{parse_with_budget, to_canonical_bytes, CValue};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

type Fields = BTreeMap<String, CValue>;
type Flags<'a> = BTreeMap<&'a str, &'a str>;
const MAX_PLAN: usize = 16 << 20;
const MAX_ENTRIES: usize = 10_000;

fn linked(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        std::os::windows::fs::MetadataExt::file_attributes(m) & 0x400 != 0
    }
    #[cfg(not(windows))]
    m.is_symlink()
}

fn read(path: &Path, cap: usize) -> Result<Vec<u8>, String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    let m = fs::symlink_metadata(path).map_err(fail)?;
    if linked(&m) || !m.is_file() || m.len() > cap as u64 {
        return Err(format!("{}: expected bounded regular file", path.display()));
    }
    let mut data = Vec::new();
    fs::File::open(path).map_err(fail)?.take(cap as u64 + 1).read_to_end(&mut data).map_err(fail)?;
    if data.len() > cap {
        return Err(format!("{}: file too large", path.display()));
    }
    Ok(data)
}

fn write(dir: &Path, name: &str, value: &CValue) -> Result<(), String> {
    let bytes = to_canonical_bytes(value).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_PLAN {
        return Err("output too large".into());
    }
    let fail = |e: std::io::Error| format!("{}: {e}", dir.display());
    fs::create_dir_all(dir).map_err(fail)?;
    if linked(&fs::symlink_metadata(dir).map_err(fail)?) {
        return Err("refusing linked output directory".into());
    }
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp).map_err(fail)?;
    let result = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = result.and_then(|()| fs::rename(&tmp, dir.join(name))) {
        let _ = fs::remove_file(&tmp);
        return Err(fail(e));
    }
    Ok(())
}

fn json(data: &[u8]) -> Result<CValue, String> {
    parse_with_budget(data, MAX_PLAN, 32, 1_000_000).map_err(|e| e.to_string())
}

fn table(path: &str, cap: usize) -> Result<toml::Table, String> {
    let data = read(Path::new(path), cap)?;
    std::str::from_utf8(&data).map_err(|_| "invalid UTF-8")?.parse().map_err(|_| format!("{path}: invalid TOML"))
}

fn text(s: &str) -> CValue {
    CValue::Str(s.into())
}

fn strings(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

fn string<'a>(fields: &'a Fields, key: &str) -> Result<&'a str, String> {
    match fields.get(key) {
        Some(CValue::Str(s)) if !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control) => Ok(s),
        _ => Err(format!("invalid {key}")),
    }
}

fn flag(fields: &Fields, key: &str) -> Result<Option<bool>, String> {
    match fields.get(key) {
        Some(CValue::Bool(b)) => Ok(Some(*b)),
        None => Ok(None),
        _ => Err(format!("invalid {key} flag")),
    }
}

fn app_id(id: &str) -> bool {
    !matches!(id, "fid" | "fid-verify")
        && (2..=16).contains(&id.len())
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn packages(apps: &toml::Table, status: &Fields) -> Result<(Vec<String>, bool), String> {
    let mut listed = BTreeMap::new();
    for row in apps.get("app").and_then(toml::Value::as_array).ok_or("missing app list")? {
        let id = row.get("id").and_then(toml::Value::as_str).ok_or("missing app id")?;
        if !app_id(id) || listed.insert(id, ()).is_some() {
            return Err("invalid, reserved or duplicate app id".into());
        }
    }
    let Some(CValue::Arr(rows)) = status.get("apps") else { return Err("missing status apps".into()) };
    let mut ids = vec!["fid".to_owned(), "fid-verify".to_owned()];
    let mut internal = false;
    for row in rows {
        let CValue::Obj(fields) = row else { return Err("invalid status entry".into()) };
        let id = string(fields, "id")?;
        if listed.remove(id).is_none() {
            return Err(format!("PLAN-UNKNOWN-APP {id}"));
        }
        let state = fields.get("status").map(|_| string(fields, "status")).transpose()?;
        let manifest = flag(fields, "manifest")?;
        match (manifest, state) {
            (Some(false), None) | (None | Some(false), Some("planned")) => {}
            (None | Some(true), Some("alpha" | "beta" | "stable")) => {
                let placeholder = flag(fields, "branding_placeholder")?;
                if manifest == Some(true) && placeholder.is_none() {
                    return Err(format!("missing branding_placeholder for {id}"));
                }
                internal |= placeholder.unwrap_or(false);
                ids.push(id.into());
            }
            _ => return Err(format!("invalid app status for {id}")),
        }
    }
    if let Some(id) = listed.keys().next() {
        return Err(format!("PLAN-UNKNOWN-APP {id}"));
    }
    ids.sort();
    Ok((ids, internal))
}

fn entry(os: &str, arch: &str, package: &str, tier: Tier, version: &str) -> Result<Fields, String> {
    let (kind, binary) = match package {
        "fid" => ("cli", package.to_owned()),
        "fid-verify" => ("verify", package.to_owned()),
        // The window of the first release is a crate of its own name (VIZ.SHELL.DOCK.WINDOW).
        "inspect" => ("app", "fid-desktop".to_owned()),
        id if app_id(id) => ("app", format!("fid-app-{id}")),
        _ => return Err("invalid package".into()),
    };
    let ext = match os {
        "windows" => "msi",
        "macos" if kind == "app" => "dmg",
        _ => "tar.gz",
    };
    let name = format!("metrologymaven-{package}-{version}-{os}-{arch}.{ext}");
    Ok(Fields::from([
        ("package".into(), text(package)),
        ("kind".into(), text(kind)),
        ("os".into(), text(os)),
        ("arch".into(), text(arch)),
        ("tier".into(), text(tier.name())),
        ("target".into(), text(&matrix::target(os, arch)?)),
        ("contents".into(), strings(&[&binary])),
        ("assets".into(), strings(&["licences", "docs"])),
        ("file_name".into(), text(&name)),
    ]))
}

fn generate(opts: &Flags<'_>) -> Result<CValue, String> {
    let matrix = table(required(opts, "--matrix")?, 1 << 20)?;
    let platforms = matrix::platforms(&matrix, required(opts, "--phase")?)?;
    let apps = table(required(opts, "--apps")?, 64 << 10)?;
    let CValue::Obj(status) = json(&read(Path::new(required(opts, "--status")?), MAX_PLAN)?)? else {
        return Err("invalid app status document".into());
    };
    // An exported header.version describes the generator. The release version
    // defaults to this workspace's version unless the release input pins one.
    let version = match status.get("version") {
        None => env!("CARGO_PKG_VERSION"),
        Some(_) => string(&status, "version")?,
    };
    parse_version(version).map_err(|_| "invalid release version")?;
    let (packages, internal) = packages(&apps, &status)?;
    if platforms.len().saturating_mul(packages.len()) > MAX_ENTRIES {
        return Err("too many packages".into());
    }
    let mut artefacts = Vec::new();
    for ((os, arch), tier) in platforms {
        for package in &packages {
            artefacts.push(CValue::Obj(entry(os, arch, package, tier, version)?));
        }
    }
    Ok(CValue::Obj(Fields::from([
        ("version".into(), text(version)),
        ("branding_placeholder".into(), CValue::Bool(internal)),
        ("artefacts".into(), CValue::Arr(artefacts)),
    ])))
}

fn required<'a>(opts: &Flags<'a>, key: &str) -> Result<&'a str, String> {
    opts.get(key).copied().ok_or_else(|| format!("missing {key}"))
}

fn flags<'a>(args: &'a [String], keys: &[&str]) -> Result<Flags<'a>, String> {
    let mut opts = Flags::new();
    let mut it = args.iter().map(String::as_str).peekable();
    while let Some(key) = it.next() {
        if !keys.contains(&key) || opts.contains_key(key) {
            return Err(format!("unknown or repeated flag {key}"));
        }
        let value = if key == "--check" && it.peek().is_none_or(|s| s.starts_with("--")) {
            ""
        } else {
            it.next().filter(|s| !s.is_empty() && !s.starts_with("--")).ok_or_else(|| format!("missing {key} value"))?
        };
        opts.insert(key, value);
    }
    Ok(opts)
}

fn run_plan(args: &[String]) -> Result<bool, String> {
    let inputs = ["--matrix", "--apps", "--status", "--phase"];
    let opts = flags(args, &["--matrix", "--apps", "--status", "--phase", "--out", "--check", "--plan"])?;
    let Some(&check_path) = opts.get("--check") else {
        if opts.contains_key("--plan") {
            return Err("--plan requires --check".into());
        }
        write(Path::new(required(&opts, "--out")?), "package-plan.json", &generate(&opts)?)?;
        return Ok(true);
    };
    let file = match (check_path, opts.get("--plan"), opts.get("--out")) {
        ("", Some(&path), None) => PathBuf::from(path),
        ("", None, Some(dir)) => Path::new(dir).join("package-plan.json"),
        ("", None, None) => PathBuf::from("package-plan.json"),
        (path, None, None) => PathBuf::from(path),
        _ => return Err("ambiguous plan path".into()),
    };
    let doc = json(&read(&file, MAX_PLAN)?)?;
    builds::validate(&doc)?;
    if inputs.iter().any(|k| opts.contains_key(k)) && doc != generate(&opts)? {
        return Err("PLAN-MISMATCH".into());
    }
    Ok(true)
}

fn finish(result: Result<bool, String>) -> ExitCode {
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) if e.starts_with("PLAN-") || e.starts_with("PKG-") => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("INPUT-PARSE {e}");
            ExitCode::from(2)
        }
    }
}

/// Write or validate a package plan. Pass only arguments following pkg-plan.
pub fn plan(args: &[String]) -> ExitCode {
    finish(run_plan(args))
}

/// Write the release gate verdict. Pass only arguments following pkg-gate.
pub fn gate(args: &[String]) -> ExitCode {
    finish(builds::run(args))
}
