//! Post-launch reviews (OUTR.LAUNCH.REVIEW). The caller supplies the calendar date.
//! The CLI reads local files only. The scheduled workflow owns tracker reconciliation.
#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use crate::ann_check::Report;
use crate::{cli_util::Args, launch_gate, launch_plan};
use fid_vocab::RuleSet;
use pulldown_cmark::{Event, Parser, Tag};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const SECTIONS: [&str; 3] = ["What was announced", "Issues found", "Changes proposed"];

/// Proleptic Gregorian day number, with March as the first month of each year.
fn ordinal(date: &str) -> Result<i32, String> {
    if !launch_plan::is_iso_date(date) {
        return Err(format!("BadDate: {date}"));
    }
    let mut fields = date.split('-').filter_map(|s| s.parse::<i32>().ok());
    let (Some(mut year), Some(mut month), Some(day)) = (fields.next(), fields.next(), fields.next()) else {
        return Err(format!("BadDate: {date}"));
    };
    if month <= 2 {
        month += 12;
        year -= 1;
    }
    Ok(year * 365 + year.div_euclid(4) - year.div_euclid(100)
        + year.div_euclid(400)
        + (153 * (month - 3) + 2) / 5
        + day)
}

/// Use CommonMark source ranges so an unrelated link, an empty destination or a code block
/// cannot turn a bare issue reference into a link. Keep line numbers in the original file.
fn check_body(name: &str, text: &str, out: &mut Report) -> Result<(), String> {
    let mut sections = BTreeSet::new();
    let mut links = Vec::new();
    for (event, span) in Parser::new(text).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { .. }) => {
                if let Some(heading) = text.get(span) {
                    sections.insert(heading.trim().trim_matches('#').trim());
                }
            }
            Event::Start(Tag::Link { dest_url, .. }) if !dest_url.trim().is_empty() => links.push(span),
            _ => {}
        }
    }
    for expected in SECTIONS {
        if !sections.contains(expected) {
            out.add(name, "section_missing", expected, None)?;
        }
    }
    let mut links = links.into_iter().peekable();
    let mut line = 1;
    let bytes = text.as_bytes();
    for (i, &c) in bytes.iter().enumerate() {
        if c == b'\n' {
            line += 1;
        }
        if c != b'#' || !bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
            continue;
        }
        while links.peek().is_some_and(|r| r.end <= i) {
            links.next();
        }
        if !links.peek().is_some_and(|r| r.contains(&i)) {
            let end = i + 1 + bytes.iter().skip(i + 1).take_while(|c| c.is_ascii_digit()).count();
            out.add(name, "issue_unlinked", text.get(i..end).unwrap_or("#"), Some(line))?;
        }
    }
    Ok(())
}

fn check_entry(
    name: &str,
    text: &str,
    announced: &BTreeMap<String, String>,
    named: &mut BTreeSet<String>,
    rules: &RuleSet,
    out: &mut Report,
) -> Result<(), String> {
    let mut findings = Report::default();
    let entry = launch_plan::parse_review(text, name);
    let mut reviewed = None;
    match entry {
        Err(error) => {
            let fields = launch_gate::parse_frontmatter(text).unwrap_or_default();
            if let Some(Some(id)) = fields.get("milestone") {
                named.insert(id.clone());
            }
            for key in ["milestone", "announced", "changes"] {
                if !fields.contains_key(key) {
                    findings.add(name, "field_missing", key, None)?;
                }
            }
            if findings.ok() {
                return Err(error.to_string());
            }
        }
        Ok(entry) => {
            named.insert(entry.milestone.clone());
            if entry.milestone.trim().is_empty() {
                findings.add(name, "field_missing", "milestone", None)?;
            }
            if entry.announced.trim().is_empty() {
                findings.add(name, "field_missing", "announced", None)?;
            } else if announced.get(&entry.milestone) != Some(&entry.announced) {
                findings.add(name, "announced_mismatch", &format!("{} {}", entry.milestone, entry.announced), None)?;
            } else {
                reviewed = Some(entry.milestone);
            }
        }
    }
    check_body(name, text, &mut findings)?;
    findings.lint(name, text, rules)?;
    if findings.ok() {
        out.reviewed.extend(reviewed);
    }
    out.extend(findings)
}

pub(crate) fn check(args: &Args, rules: &RuleSet) -> Result<Report, String> {
    let today = ordinal(args.required("--today")?)?;
    let criteria = launch_gate::read_criteria(Path::new(args.required("--criteria")?)).map_err(|e| e.to_string())?;
    let announced: BTreeMap<_, _> =
        criteria.milestones.into_iter().filter_map(|m| Some((m.id, m.announced?.date))).collect();
    let dir = Path::new(args.required("--reviews")?);
    let unreadable = |e: std::io::Error| format!("InputUnreadable: {}: {e}", dir.display());
    let mut names = BTreeSet::new();
    for (n, entry) in std::fs::read_dir(dir).map_err(unreadable)?.enumerate() {
        if n >= launch_plan::MAX_REVIEW_FILES {
            return Err("InputUnreadable: too many review entries".into());
        }
        let entry = entry.map_err(unreadable)?;
        let name = entry.file_name().into_string().map_err(|_| "InputUnreadable: non-UTF8 file name")?;
        if name.ends_with(".md") && name != "TEMPLATE.md" {
            if !entry.file_type().map_err(unreadable)?.is_file() {
                return Err(format!("InputUnreadable: expected regular file {name}"));
            }
            names.insert(name);
        }
    }
    let mut out = Report::default();
    let mut named = BTreeSet::new();
    for name in names {
        let text = launch_plan::read_text(&dir.join(&name)).map_err(|e| e.to_string())?;
        check_entry(&name, &text, &announced, &mut named, rules, &mut out)?;
    }
    for (id, date) in announced {
        if today - ordinal(&date)? > 30 && !named.contains(&id) {
            out.add(&id, "review_overdue", &date, None)?;
        }
    }
    Ok(out)
}
