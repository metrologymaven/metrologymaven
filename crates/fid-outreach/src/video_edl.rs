//! Recording edit lists (OUTR.CONTENT.VIDEO.REC). Only hash cut sources that are named
//! by a capture attachment, and cache the result when several cuts use one segment.
use crate::site::import::hash_file;
use crate::video_encoded::{self, Compare, Compared, Cut};
use crate::video_package::{file, io_error, metadata, read, string, Finding, Object, TEXT_LIMIT};
use fid_canon::CValue;
use fid_types::{CommandId, CommandName, Digest};
use std::collections::BTreeMap;
use std::path::Path;
use toml::Value;

pub(crate) const JOURNAL_LIMIT: u64 = 64 * 1024 * 1024;
const EDIT: &str = "edit.toml";

pub(crate) struct Edits {
    pub duration_ns: u64,
    cuts: Vec<(Cut, Digest)>,
}

// Round the input once at nanosecond resolution. Comparing accumulated f64 seconds
// against WebVTT milliseconds would misclassify cues exactly on an edit boundary.
fn ns(t: &toml::Table, key: &str) -> Option<u64> {
    let seconds = match t.get(key)? {
        Value::Integer(i) => *i as f64,
        Value::Float(f) => *f,
        _ => return None,
    };
    (0.0..=9_000_000.0).contains(&seconds).then(|| (seconds * 1e9).round() as u64)
}

pub(crate) fn parse(root: &Path, findings: &mut Vec<Finding>) -> Result<Edits, String> {
    let text = read(&root.join(EDIT), TEXT_LIMIT)?;
    let mut result = Edits { duration_ns: 0, cuts: Vec::new() };
    let Ok(doc) = text.parse::<toml::Table>() else {
        findings.push(Finding::new(EDIT, "operation_not_allowed"));
        return Ok(result);
    };
    if doc.get("version").and_then(Value::as_integer) != Some(1) || doc.len() != 2 {
        findings.push(Finding::new(EDIT, "operation_not_allowed"));
    }
    let Some(ops) = doc.get("op").and_then(Value::as_array).filter(|v| !v.is_empty()) else {
        findings.push(Finding::new(EDIT, "operation_not_allowed"));
        return Ok(result);
    };
    if ops.len() > 10_000 {
        return Err("InputUnreadable: too many operations".into());
    }
    for (i, op) in ops.iter().enumerate() {
        let index = i + 1;
        let issue = |code| Finding::new(EDIT, code).at("operation", index);
        let Some(t) = op.as_table() else {
            findings.push(issue("operation_not_allowed"));
            continue;
        };
        let get = |k: &str| t.get(k).and_then(Value::as_str);
        let duration = match get("kind") {
            Some("cut") => {
                if t.keys().any(|k| !matches!(k.as_str(), "kind" | "segment" | "start_s" | "end_s")) {
                    findings.push(issue("operation_not_allowed"));
                }
                match get("segment").and_then(|s| Digest::parse(s).ok()) {
                    Some(segment) => {
                        // Times that cannot be read are reported below, and cover nothing.
                        let (start_ns, end_ns) = (ns(t, "start_s").unwrap_or(1), ns(t, "end_s").unwrap_or(0));
                        let alone = ops.len() == 1;
                        result.cuts.push((Cut { index, start_ns, end_ns, alone }, segment));
                    }
                    None => findings.push(issue("segment_not_journaled")),
                }
                ns(t, "start_s").zip(ns(t, "end_s")).and_then(|(start, end)| end.checked_sub(start))
            }
            Some("title") => {
                if !get("text").is_some_and(|s| {
                    !s.trim().is_empty() && !s.contains(['<', '>']) && !s.chars().any(char::is_control)
                }) || t.keys().any(|k| !matches!(k.as_str(), "kind" | "text" | "duration_s"))
                {
                    findings.push(issue("operation_not_allowed"));
                }
                let duration = ns(t, "duration_s");
                if t.get("duration_s").is_some_and(|d| match d {
                    Value::Integer(n) => *n > 10,
                    Value::Float(n) => n.is_finite() && *n > 10.0,
                    _ => false,
                }) {
                    findings.push(issue("title_too_long"));
                }
                duration
            }
            _ => {
                findings.push(issue("operation_not_allowed"));
                continue;
            }
        };
        if let Some(total) = duration.filter(|d| *d > 0).and_then(|d| result.duration_ns.checked_add(d)) {
            result.duration_ns = total;
        } else {
            findings.push(issue("bad_times"));
        }
    }
    Ok(result)
}

fn object<'a>(obj: &'a Object, key: &str) -> Option<&'a Object> {
    match obj.get(key)? {
        CValue::Obj(o) => Some(o),
        _ => None,
    }
}

// The journal projection has command and segment fields. Also accept the full
// header/payload form, taking the command only from the header in that case.
fn attachment(row: &Object) -> Option<Digest> {
    let (id, args) = if row.contains_key("header") {
        let header = object(row, "header")?;
        if string(header, "kind") != Some("command") {
            return None;
        }
        let command = object(header, "command")?;
        let name = CommandName::parse(string(command, "id")?).ok()?;
        let CValue::Num(major) = command.get("major")? else {
            return None;
        };
        if major.fract() != 0.0 || *major < 1.0 {
            return None;
        }
        (CommandId::new(&name, *major as u32).ok()?, object(object(row, "payload")?, "args")?)
    } else {
        let id = match (row.get("command"), row.get("command_id")) {
            (Some(CValue::Str(s)), None) | (None, Some(CValue::Str(s))) => CommandId::parse(s).ok()?,
            _ => return None,
        };
        let args = match row.get("args") {
            Some(CValue::Obj(obj)) if !row.contains_key("segment") => obj,
            None => row,
            _ => return None,
        };
        (id, args)
    };
    if id.name() != "capture.attach_segment" || id.major() == 0 {
        return None;
    }
    Digest::parse(string(args, "segment")?).ok()
}

fn journal_segments(journal: &str) -> Result<BTreeMap<Digest, ()>, String> {
    let mut result = BTreeMap::new();
    for (i, line) in journal.lines().enumerate() {
        if i >= 200_000 || line.len() > TEXT_LIMIT as usize {
            return Err("InputUnreadable: journal limit".into());
        }
        let Ok(CValue::Obj(row)) = fid_canon::parse_with_limits(line.as_bytes(), TEXT_LIMIT as usize, 64) else {
            return Err(format!("InputUnreadable: journal line {}", i + 1));
        };
        if let Some(segment) = attachment(&row) {
            result.insert(segment, ());
        }
    }
    Ok(result)
}

fn check_segment(dir: &Path, id: Digest) -> Result<Option<&'static str>, String> {
    let path = dir.join(format!("{}.webm", id.hex()));
    if !file(&path)? {
        return Ok(Some("segment_missing"));
    }
    if metadata(&path)?.is_some_and(|m| m.len() > 1_000_000_000) {
        return Err("InputUnreadable: oversized segment".into());
    }
    Ok((hash_file(&path).map_err(io_error)? != id).then_some("segment_digest_mismatch"))
}

/// Checks where every cut comes from. Returns the comparison of an encoded file with
/// its frames, when there was one.
pub(crate) fn verify(
    root: &Path,
    edits: &Edits,
    journal: Option<&str>,
    how: &Compare,
    findings: &mut Vec<Finding>,
) -> Result<Option<Compared>, String> {
    let segments = root.join("segments");
    let exists = metadata(&segments)?.is_some_and(|m| m.is_dir());
    let attached = journal.map(journal_segments).transpose()?.unwrap_or_default();
    let encoding = video_encoded::record(root)?;
    // A package that says its file was encoded from frames is about that file and nothing else.
    let elsewhere = edits.cuts.is_empty() || edits.cuts.iter().any(|(_, id)| attached.contains_key(id));
    if file(&root.join(video_encoded::RECORD))? && elsewhere {
        findings.push(Finding::new(EDIT, "encoding_not_whole"));
    }
    let mut compared = None;
    let mut cache = BTreeMap::new();
    for (cut, id) in &edits.cuts {
        let (index, id) = (cut.index, *id);
        if let Some(encoding) = encoding.as_ref().filter(|e| e.media == id && !attached.contains_key(&id)) {
            compared = compared.or(video_encoded::check(root, encoding, cut, journal, how, findings)?);
            continue;
        }
        let code = if !attached.contains_key(&id) {
            Some("segment_not_journaled")
        } else if !exists {
            Some("segment_missing")
        } else if let Some(cached) = cache.get(&id) {
            *cached
        } else {
            let checked = check_segment(&segments, id)?;
            cache.insert(id, checked);
            checked
        };
        if let Some(code) = code {
            findings.push(Finding::new(EDIT, code).at("operation", index));
        }
    }
    Ok(compared)
}
