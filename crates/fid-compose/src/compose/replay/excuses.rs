//! What makes an entry differ although nothing speaks against it: another form of the scan reports, the name of a file
//! that was in the export folder, and another version of the layout of reports (`CORE.RPL.EXEC.REPORT` REQ-024 to
//! REQ-026). Each is an excuse for what it explains and for nothing else in the entry. The caller has seen that the
//! decisions are the same.

use fid_canon::CValue;
use fid_journal::OutputDigest;
use fid_report_out::sheet::csv::{is_table_ending, EXPORT_CSV, META_FILE};
use fid_report_out::ExportName;

fn member<'a>(v: &'a CValue, key: &str) -> Option<&'a CValue> {
    if let CValue::Obj(o) = v {
        o.get(key)
    } else {
        None
    }
}

fn member_mut<'a>(v: &'a mut CValue, key: &str) -> Option<&'a mut CValue> {
    if let CValue::Obj(o) = v {
        o.get_mut(key)
    } else {
        None
    }
}

fn word<'a>(v: &'a CValue, key: &str) -> Option<&'a str> {
    if let Some(CValue::Str(s)) = member(v, key) {
        Some(s)
    } else {
        None
    }
}

/// What the export `command` of a report wrote in its only event `events`.
fn data_of<'a>(command: &str, events: &'a [CValue]) -> Option<&'a CValue> {
    let [event] = events else { return None };
    let body = member(event, "body")?;
    let of_it = word(event, "type") == Some(command) && word(body, "inspection") == Some(crate::reporting::OUTPUT);
    member(body, "data").filter(|data| of_it && member(data, "export").is_some())
}

/// Gives the files of the export in `event` the names as the commands write them, composed (NFC).
fn compose_names(event: &mut CValue) {
    let export = member_mut(event, "body").and_then(|b| member_mut(b, "data")).and_then(|d| member_mut(d, "export"));
    let Some(CValue::Arr(files)) = export.and_then(|e| member_mut(e, "files")) else { return };
    for file in files {
        if let Some(CValue::Str(name)) = member_mut(file, "name") {
            if let Ok(asked) = ExportName::parse(name) {
                *name = asked.as_str().to_owned();
            }
        }
    }
}

fn composed(events: &[CValue]) -> Vec<CValue> {
    let mut events = events.to_vec();
    events.iter_mut().for_each(compose_names);
    events
}

/// Whether two entries of a scan command differ only in what the form of its reports can change: the results and their
/// digests, and not what the command was given or what it made.
pub(super) fn only_the_results(
    recorded: (Option<&CValue>, &[OutputDigest]),
    made: (&[CValue], &[OutputDigest]),
) -> bool {
    let (Some(CValue::Arr(events)), outputs) = recorded else { return false };
    let names = |outputs: &[OutputDigest]| outputs.iter().map(|o| o.entity.clone()).collect::<Vec<_>>();
    let ([was], [is]) = (events.as_slice(), made.0) else { return false };
    names(outputs) == names(made.1) && without_results(was) == without_results(is)
}

/// What stands for a result: that there is one, or that there is none.
fn blank(v: &mut CValue) {
    *v = CValue::Bool(match v {
        CValue::Null => false,
        CValue::Arr(items) => !items.is_empty(),
        _ => true,
    });
}

fn without_results(event: &CValue) -> CValue {
    let mut event = event.clone();
    let Some(CValue::Obj(body)) = member_mut(&mut event, "body") else { return event };
    for key in ["result_digest", "manifest", "blob_refs", crate::scan::POINTS_EVENT] {
        body.get_mut(key).map(blank);
    }
    if let Some(CValue::Arr(rows)) = body.get_mut("project_outputs") {
        for row in rows {
            if let CValue::Obj(row) = row {
                row.remove("digest");
            }
        }
    }
    event
}

/// Why a difference says nothing, if it is only that an earlier program took the name of a file that was in the export
/// folder: the replay has another folder.
pub(super) fn respelled(command: &str, recorded: Option<&CValue>, made: &[CValue]) -> Option<String> {
    let Some(CValue::Arr(recorded)) = recorded else { return None };
    data_of(command, recorded)?;
    let composed = composed(recorded);
    (composed != *recorded && composed == made).then(|| {
        "the export took the name of a file that was in the folder, which is composed in another way than the name it \
         was given, and the entry does not hold what was in the folder"
            .to_owned()
    })
}

/// Why an export with another layout cannot be compared. `None` if it differs in more than the layout can explain.
pub(super) fn other_layout(command: &str, recorded: Option<&CValue>, made: &[CValue]) -> Option<String> {
    let Some(CValue::Arr(recorded)) = recorded else { return None };
    let recorded = composed(recorded);
    let (was, is) = (data_of(command, &recorded)?, data_of(command, made)?);
    let by = |data| {
        let renderer = member(member(data, "export")?, "renderer")?;
        Some((word(renderer, "id")?, word(renderer, "version")?))
    };
    let ((format, old), (now, new)) = (by(was)?, by(is)?);
    let (was_apart, is_apart) = (apart_from_layout(was)?, apart_from_layout(is)?);
    if format != now || !came_before(old, new) || was_apart != is_apart {
        return None;
    }
    let same = member(was, "report") == member(is, "report");
    // Of the same report the content has to be the same, where an entry holds it.
    let content = |data| member(data, "content").filter(|c| !matches!(c, CValue::Null));
    if let (true, Some(a), Some(b)) = (same, content(was), content(is)) {
        if a != b {
            return None;
        }
    }
    let checked = if same {
        "The report that it was made of is the same; the file was not compared"
    } else {
        "This program makes another report of the project, so the file was not compared and the values in it were not \
         checked"
    };
    Some(format!(
        "the export was written with the layout {format} {old}, and this program writes {format} {new}. {checked}"
    ))
}

/// Whether there was a layout `old` before the layout `new`. Each change of a layout counts the middle number up, from
/// 1.0.0 on; a test holds the formats to that.
fn came_before(old: &str, new: &str) -> bool {
    let middle = |version: &str| {
        let digits = version.strip_prefix("1.")?.strip_suffix(".0")?;
        digits.parse::<u32>().ok().filter(|n| n.to_string() == digits)
    };
    matches!((middle(old), middle(new)), (Some(old), Some(new)) if old < new)
}

/// What an export says apart from the report, the version of its layout and what is in its files. `None` if that is
/// nothing that an export writes.
fn apart_from_layout(data: &CValue) -> Option<CValue> {
    let mut data = data.clone();
    let CValue::Obj(o) = &mut data else { return None };
    o.remove("content");
    let report = o.remove("report")?;
    let CValue::Obj(export) = o.get_mut("export")? else { return None };
    // The export names the report too.
    if export.remove("report")? != report || !is_digest(&report) {
        return None;
    }
    let tables = export.get("type") == Some(&CValue::Str(EXPORT_CSV.to_owned()));
    let CValue::Obj(renderer) = export.get_mut("renderer")? else { return None };
    renderer.remove("version");
    let CValue::Arr(files) = export.get_mut("files")? else { return None };
    for file in files.iter_mut() {
        let CValue::Obj(file) = file else { return None };
        let size = file.remove("bytes")?;
        if !is_size(&size) || !is_digest(&file.remove("sha256")?) {
            return None;
        }
    }
    if tables {
        // Which tables there are belongs to the layout, but not what their files are called. The record beside them has
        // the name that was asked for and comes last.
        let record = files.pop()?;
        let base = word(&record, "name")?.strip_suffix(META_FILE)?;
        let mut names = std::collections::BTreeSet::new();
        for file in files.iter() {
            let name = word(file, "name")?;
            let ending = name.strip_prefix(base)?;
            let members = if let CValue::Obj(o) = file { o.len() } else { 0 };
            if !is_table_ending(ending)
                || !names.insert(name)
                || members != 2
                || member(file, "root") != member(&record, "root")
            {
                return None;
            }
        }
        *files = vec![record];
    }
    Some(data)
}

fn is_digest(v: &CValue) -> bool {
    matches!(v, CValue::Str(s) if fid_types::Digest::parse(s).is_ok())
}

/// A journal that was read holds a number for the size, and a handler an integer.
fn is_size(v: &CValue) -> bool {
    match v {
        CValue::U64(_) => true,
        CValue::Num(n) => *n >= 0. && n.fract() == 0.,
        CValue::Str(s) => s.parse::<u64>().is_ok(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::came_before;

    #[test]
    fn a_layout_that_never_was_excuses_nothing() {
        for old in ["1.0.0", "1.2.0"] {
            assert!(came_before(old, "1.3.0"), "{old}");
        }
        for old in ["1.3.0", "1.4.0", "1.02.0", "1.2.1", "2.0.0", "0.9.0", "1.+1.0", "1..0", "", "x", "1.2.0 "] {
            assert!(!came_before(old, "1.3.0"), "{old}");
        }
    }
}
