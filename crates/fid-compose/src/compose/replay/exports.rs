//! What makes the entry of an exported report differ although nothing speaks against it: the name of a file that was in
//! the export folder, and another version of the layout of reports.

use fid_canon::CValue;
use fid_report_out::sheet::csv::{EXPORT_CSV, META_FILE};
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

/// Why a difference says nothing, if it is only that an earlier program took the name of a file that was in the export
/// folder: the replay has another folder.
pub(super) fn respelled(command: &str, recorded: Option<&CValue>, made: &[CValue]) -> Option<String> {
    let Some(CValue::Arr(recorded)) = recorded else { return None };
    data_of(command, recorded)?;
    (composed(recorded) == made).then(|| {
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
    if format != now || !came_before(old, new) || apart_from_layout(was) != apart_from_layout(is) {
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

/// What an export says apart from the report, the version of its layout and what is in its files.
fn apart_from_layout(data: &CValue) -> CValue {
    let mut data = data.clone();
    if let CValue::Obj(o) = &mut data {
        o.remove("report");
        o.remove("content");
    }
    let Some(export) = member_mut(&mut data, "export") else { return data };
    let tables = word(export, "type") == Some(EXPORT_CSV);
    if let CValue::Obj(o) = export {
        o.remove("report");
        if let Some(CValue::Obj(renderer)) = o.get_mut("renderer") {
            renderer.remove("version");
        }
        if let Some(CValue::Arr(files)) = o.get_mut("files") {
            for file in files.iter_mut() {
                // Which tables there are belongs to the layout. The record beside them has the name that was asked for.
                let table = tables && word(file, "name").is_some_and(|name| !name.ends_with(META_FILE));
                if let CValue::Obj(file) = file {
                    file.remove("bytes");
                    file.remove("sha256");
                    if table {
                        file.remove("name");
                    }
                }
            }
            files.dedup();
        }
    }
    data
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
