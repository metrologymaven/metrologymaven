//! The registry export is data. Resolve paths using Windows syntax on every host.
use super::{field, read, Check, Entries, Map, DUP, FIELD, MIB, MISSING};
use std::path::Path;
use toml::{Table, Value};

fn decode(bytes: &[u8]) -> Check<String> {
    if let Some(data) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let (pairs, tail) = data.as_chunks::<2>();
        if tail.is_empty() {
            let units = pairs.iter().copied().map(u16::from_le_bytes);
            return char::decode_utf16(units).collect::<Result<String, _>>().map_err(|_| format!("{FIELD} UTF-16"));
        }
        return Err(format!("{FIELD} truncated UTF-16"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| format!("{FIELD} registry encoding"))?;
    Ok(text.trim_start_matches('\u{feff}').to_owned())
}

fn quoted(s: &str) -> Check<String> {
    let inner = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).ok_or(FIELD)?;
    let mut chars = inner.chars();
    let mut value = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => value.push(chars.next().filter(|c| matches!(c, '\\' | '"')).ok_or(FIELD)?),
            '"' => return Err(format!("{FIELD} invalid registry string")),
            _ => value.push(ch),
        }
    }
    Ok(value)
}

fn valid_path(exe: &str) -> bool {
    let Some((drive, path)) = exe.split_once(":\\") else {
        return false;
    };
    drive.len() == 1
        && drive.starts_with(|c: char| c.is_ascii_alphabetic())
        && path.to_ascii_lowercase().ends_with(".exe")
        && path
            .split('\\')
            .all(|s| !s.is_empty() && !s.ends_with([' ', '.']) && !s.contains(['<', '>', ':', '"', '/', '|', '?', '*']))
}

fn key<'a>(line: &str, map: &'a Map) -> Check<Option<(&'a str, &'static str)>> {
    let path = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')).ok_or(FIELD)?.to_ascii_lowercase();
    let Some((hive, key)) = path.split_once('\\') else {
        return Ok(None);
    };
    let scope = match hive {
        "hkey_current_user" => "user",
        "hkey_local_machine" => "machine",
        _ => return Ok(None),
    };
    if let Some(id) = map.windows.get(key) {
        return Ok(Some((id, scope)));
    }
    if key.starts_with("software\\metrology maven\\apps\\") {
        return Err(format!("{MISSING} Windows key"));
    }
    Ok(None) // Other keys in a full export do not declare apps.
}

pub(super) fn load(path: &Path, map: &Map, entries: &mut Entries) -> Check<()> {
    let data = decode(&read(path, 4 * MIB)?)?;
    let mut lines = data.lines().map(str::trim);
    if data.contains('\0') || lines.next() != Some("Windows Registry Editor Version 5.00") {
        return Err(format!("{FIELD} registry header"));
    }
    let mut current = None;
    let mut row = Table::new();
    // Finish the last section with an empty sentinel.
    for line in lines.map(Some).chain(std::iter::once(None)) {
        if line.is_none_or(|s| s.starts_with('[')) {
            if let Some((id, scope)) = current {
                if !valid_path(field(&row, "exe")?) {
                    return Err(format!("{FIELD} {id} exe"));
                }
                row.entry("id").or_insert_with(|| Value::String(String::from(id)));
                entries.add(id, scope, &row)?;
                row.clear();
            }
            let Some(section) = line else { break };
            current = key(section, map)?;
        } else if let Some(s) = line.filter(|s| current.is_some() && !s.is_empty() && !s.starts_with(';')) {
            let (name, raw) = s.split_once('=').ok_or(FIELD)?;
            let name = quoted(name.trim())?.to_ascii_lowercase();
            if !matches!(name.as_str(), "id" | "version" | "exe" | "scope") {
                return Err(format!("{FIELD} unknown registry value"));
            }
            if row.insert(name, Value::String(quoted(raw.trim())?)).is_some() {
                return Err(format!("{DUP} registry value"));
            }
        }
    }
    Ok(())
}
