//! Staged Linux roots, independent of the host's environment.
use super::{field, linked, table, utf8, Check, Entries, Map, DUP, FIELD, MAX_APPS, MISSING};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

fn directory(path: &Path) -> Check<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !linked(&meta) && meta.is_dir() => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        _ => Err(format!("{FIELD} expected directory {}", path.display())),
    }
}

fn desktop(path: &Path, exe: &str) -> Check<()> {
    let doc = utf8(path)?;
    let mut active = false;
    let mut fields = BTreeMap::new();
    for line in doc.lines().map(str::trim) {
        if line.starts_with('[') {
            active = line == "[Desktop Entry]";
        } else if active && !line.is_empty() && !line.starts_with('#') {
            let (key, value) = line.split_once('=').ok_or(FIELD)?;
            if fields.insert(key.trim(), value.trim()).is_some() {
                return Err(format!("{DUP} desktop key"));
            }
        }
    }
    let get = |k: &str| fields.get(k).copied();
    // An app that opens files says so in both places; one that does not in none.
    let command = get("Exec").ok_or_else(|| format!("{FIELD} Exec"))?;
    let file = command.strip_suffix(" %f");
    let exec = file.unwrap_or(command);
    let types = get("MimeType");
    let opens = types.is_some_and(|s| s.split(';').any(|t| t == "application/x-metrologymaven-project"));
    if get("Type") != Some("Application")
        || get("Name").is_none_or(str::is_empty)
        || get("Hidden") == Some("true")
        || opens != file.is_some()
        || opens != types.is_some()
        || !(exec == format!("\"{exe}\"") || (exec == exe && !exe.contains(' ')))
    {
        return Err(format!("{FIELD} desktop {}", path.display()));
    }
    Ok(())
}

pub(super) fn load(root: &Path, map: &Map, entries: &mut Entries) -> Check<()> {
    if !directory(root)? {
        return Err(format!("{FIELD} installation root"));
    }
    for (subdir, scope) in [(".local", "user"), ("usr", "machine")] {
        let base = root.join(subdir);
        let data = base.join("share");
        let family = data.join("metrologymaven");
        let dir = family.join("apps.d");
        if !directory(&base)? || !directory(&data)? || !directory(&family)? || !directory(&dir)? {
            continue;
        }
        let mut paths = Vec::new();
        for item in fs::read_dir(&dir).map_err(|_| FIELD)? {
            if paths.len() >= MAX_APPS {
                return Err(format!("{FIELD} too many entries"));
            }
            paths.push(item.map_err(|_| FIELD)?.path());
        }
        paths.sort();
        for path in paths {
            if path.extension().is_none_or(|ext| ext != "toml") {
                continue;
            }
            let id = path.file_stem().and_then(|s| s.to_str()).ok_or(FIELD)?;
            let desktop_file = map.desktop.get(id).ok_or_else(|| format!("{MISSING} Linux app"))?;
            let row = table(&path)?;
            let exe = field(&row, "exe")?;
            let apps = data.join("applications");
            if row.len() != 4
                || !exe.starts_with('/')
                || exe.contains(['"', '\\', '%'])
                || exe.split('/').skip(1).any(|part| matches!(part, "" | "." | ".."))
                || !directory(&apps)?
            {
                return Err(format!("{FIELD} {id} registration"));
            }
            entries.add(id, scope, &row)?;
            desktop(&apps.join(desktop_file), exe)?;
        }
    }
    Ok(())
}
