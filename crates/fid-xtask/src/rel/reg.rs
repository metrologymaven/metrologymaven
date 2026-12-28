//! ECO.REL.PKG.REG. Read the offline installation metadata without invoking an app.

mod linux;
mod windows;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;
use toml::{Table, Value};

const FIELD: &str = "REG-ENTRY-FIELD";
const MISSING: &str = "REG-MISSING-APP";
const DUP: &str = "REG-DUPLICATE";
const MIB: u64 = 1 << 20;
const MAX_APPS: usize = 1024;
type Check<T> = Result<T, String>;

struct Map {
    desktop: BTreeMap<String, String>, // App ID to desktop filename.
    windows: BTreeMap<String, String>, // Case-folded key to app ID.
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0 // Includes directory junctions.
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn read(path: &Path, limit: u64) -> Check<Vec<u8>> {
    let invalid = || format!("{FIELD} {}", path.display());
    let meta = fs::symlink_metadata(path).map_err(|_| invalid())?;
    if linked(&meta) || !meta.is_file() || meta.len() > limit {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    fs::File::open(path).and_then(|f| f.take(limit + 1).read_to_end(&mut bytes)).map_err(|_| invalid())?;
    if bytes.len() as u64 > limit {
        return Err(invalid());
    }
    Ok(bytes)
}

fn utf8(path: &Path) -> Check<String> {
    String::from_utf8(read(path, MIB)?).map_err(|_| format!("{FIELD} {} UTF-8", path.display()))
}

fn table(path: &Path) -> Check<Table> {
    utf8(path)?.parse().map_err(|_| format!("{FIELD} {} TOML", path.display()))
}

fn field<'a>(row: &'a Table, key: &str) -> Check<&'a str> {
    row.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
        .ok_or_else(|| format!("{FIELD} {key}"))
}

fn rows(path: &Path) -> Check<BTreeMap<String, Table>> {
    let Some(Value::Array(rows)) = table(path)?.remove("app") else {
        return Err(format!("{FIELD} app"));
    };
    if rows.is_empty() || rows.len() > MAX_APPS {
        return Err(format!("{FIELD} app count"));
    }
    let mut result = BTreeMap::new();
    for item in rows {
        let Value::Table(row) = item else {
            return Err(format!("{FIELD} app"));
        };
        let id = field(&row, "id")?.to_owned();
        if !(2..=16).contains(&id.len())
            || !id.starts_with(|c: char| c.is_ascii_lowercase())
            || !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(format!("{FIELD} id"));
        }
        if result.insert(id.clone(), row).is_some() {
            return Err(format!("{DUP} id {id}"));
        }
    }
    Ok(result)
}

fn name(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn mapping(apps: &Path, registration: &Path) -> Check<Map> {
    let ids: BTreeSet<_> = rows(apps)?.into_keys().collect();
    let records = rows(registration)?;
    let registered = records.keys().cloned().collect();
    if let Some(id) = ids.symmetric_difference(&registered).next() {
        return Err(format!("{MISSING} {id}"));
    }
    let mut map = Map { desktop: BTreeMap::new(), windows: BTreeMap::new() };
    let mut unique = BTreeSet::new();
    for (id, row) in records {
        let bundle = field(&row, "bundle_id")?;
        let win_key = field(&row, "win_key")?.to_ascii_lowercase();
        let desktop = field(&row, "desktop_file")?;
        for (key, value) in [("bundle_id", bundle), ("win_key", win_key.as_str()), ("desktop_file", desktop)] {
            if !unique.insert((key, value.to_ascii_lowercase())) {
                return Err(format!("{DUP} {key} {id}"));
            }
        }
        if row.len() != 4
            || !bundle.contains('.')
            || !bundle.split('.').all(name)
            || !win_key.starts_with("software\\")
            || !win_key.split('\\').all(|p| {
                !p.is_empty() && p.trim() == p && p.bytes().all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
            })
            || !desktop.to_ascii_lowercase().ends_with(".desktop")
            || !desktop.split('.').all(name)
        {
            return Err(format!("{FIELD} map {id}"));
        }
        map.windows.insert(win_key, id.clone());
        map.desktop.insert(id, desktop.to_owned());
    }
    Ok(map)
}

#[derive(Default)]
struct Entries(BTreeMap<String, BTreeMap<String, String>>);

impl Entries {
    fn add(&mut self, id: &str, expected: &str, row: &Table) -> Check<()> {
        let version = field(row, "version")?;
        let exe = field(row, "exe")?;
        let scope = field(row, "scope")?;
        if field(row, "id")? != id || scope != expected || super::version::parse_version(version).is_err() {
            return Err(format!("{FIELD} {id} id/version/scope"));
        }
        let line = format!("{id} {version} {scope} {exe}");
        if self.0.entry(id.to_owned()).or_default().insert(scope.to_owned(), line).is_some() {
            return Err(format!("{DUP} {id} {scope}"));
        }
        Ok(())
    }
}

fn check(args: &[String]) -> Check<Entries> {
    let mut it = args.iter().map(String::as_str);
    let mut opts = BTreeMap::new();
    while let Some(key) = it.next() {
        let value = it.next().filter(|s| !s.is_empty() && !s.starts_with("--")).ok_or(FIELD)?;
        if !matches!(key, "--apps" | "--registration" | "--installed" | "--win-export")
            || opts.insert(key, Path::new(value)).is_some()
        {
            return Err(format!("{FIELD} arguments"));
        }
    }
    let get = |key: &str| opts.get(key).copied();
    let map = mapping(get("--apps").ok_or(FIELD)?, get("--registration").ok_or(FIELD)?)?;
    let mut entries = Entries::default();
    match (get("--installed"), get("--win-export")) {
        (None, None) => return Ok(entries),
        (Some(root), None) => linux::load(root, &map, &mut entries)?,
        (None, Some(path)) => windows::load(path, &map, &mut entries)?,
        _ => return Err(format!("{FIELD} choose one snapshot")),
    }
    if entries.0.is_empty() {
        return Err(format!("{FIELD} no registrations"));
    }
    Ok(entries)
}

/// Print effective app records only after validating the entire snapshot.
pub fn run(args: &[String]) -> ExitCode {
    match check(args) {
        Ok(entries) => {
            for scopes in entries.0.into_values() {
                if let Some(line) = scopes.get("user").or_else(|| scopes.get("machine")) {
                    println!("{line}");
                }
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
