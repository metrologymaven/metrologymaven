//! Bounded WebVTT subset and independent review check (OUTR.CONTENT.VIDEO.CAP).
use crate::site::import::{hash_bytes, is_date};
use crate::video_package::{digest, file, read, Finding, TEXT_LIMIT};
use std::path::Path;

const VTT: &str = "captions.vtt";
const REVIEW: &str = "caption-review.toml";
const TRANSCRIPT: &str = "transcript.txt";

fn number(s: &str, width: usize) -> Option<u64> {
    if s.len() != width || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn timestamp(s: &str) -> Option<u64> {
    let (hours, rest) = s.split_once(':')?;
    let (minutes, rest) = rest.split_once(':')?;
    let (seconds, millis) = rest.split_once('.')?;
    let h = number(hours, 2)?;
    let m = number(minutes, 2).filter(|v| *v < 60)?;
    let s = number(seconds, 2).filter(|v| *v < 60)?;
    let ms = number(millis, 3)?;
    Some((((h * 60 + m) * 60 + s) * 1000 + ms) * 1_000_000)
}

fn timing(line: &str) -> Option<(u64, u64)> {
    let mut words = line.split_ascii_whitespace();
    let start = timestamp(words.next()?)?;
    if words.next()? != "-->" {
        return None;
    }
    let end = timestamp(words.next()?)?;
    (end > start && words.next().is_none()).then_some((start, end))
}

fn note(line: &str) -> bool {
    line == "NOTE" || line.starts_with("NOTE ") || line.starts_with("NOTE\t")
}

fn validate(vtt: &str, transcript: &str, length: Option<u64>, findings: &mut Vec<Finding>) -> Result<(), String> {
    let normalized = vtt.strip_prefix('\u{feff}').unwrap_or(vtt).replace("\r\n", "\n").replace('\r', "\n");
    let mut blocks = normalized.split("\n\n").map(|s| s.trim_matches('\n')).filter(|s| !s.is_empty());
    let header = blocks.next().unwrap_or_default();
    if !(header == "WEBVTT" || header.starts_with("WEBVTT ") || header.starts_with("WEBVTT\t"))
        || normalized.starts_with('\n')
        || header.contains('\n')
        || header.contains("-->")
        || normalized.contains('\0')
    {
        findings.push(Finding::new(VTT, "vtt_parse").at("cue", 1));
        return Ok(());
    }
    let mut index = 0;
    let mut last_end = 0;
    let mut text = String::new();
    for block in blocks {
        let mut lines = block.lines();
        let first = lines.next().unwrap_or_default();
        if (note(first) || (first == "STYLE" && index == 0)) && !block.contains("-->") {
            continue;
        }
        index += 1;
        if index > 10_000 {
            return Err("InputUnreadable: too many cues".into());
        }
        let issue = |code| Finding::new(VTT, code).at("cue", index);
        // An optional WebVTT identifier occupies a single line above the timing.
        let times = if first.contains("-->") { Some(first) } else { lines.next() };
        let Some((start, end)) = times.and_then(timing) else {
            findings.push(issue("vtt_parse"));
            continue;
        };
        if start < last_end {
            findings.push(issue("cue_overlap"));
        }
        if length.is_some_and(|duration| end > duration) {
            findings.push(issue("cue_beyond_end"));
        }
        last_end = last_end.max(end);
        let before = text.len();
        let mut malformed = false;
        for line in lines {
            malformed |= line.contains("-->") || line.trim().is_empty();
            text.push_str(line);
            text.push(' ');
        }
        if malformed || text.len() == before {
            findings.push(issue("vtt_parse"));
        }
    }
    if index == 0 {
        findings.push(Finding::new(VTT, "vtt_parse").at("cue", 1));
    }
    if !transcript.split_whitespace().eq(text.split_whitespace()) {
        findings.push(Finding::new(TRANSCRIPT, "transcript_mismatch"));
    }
    Ok(())
}

fn review(
    root: &Path,
    roster: &str,
    author: &str,
    captions: &str,
    transcript: &str,
    findings: &mut Vec<Finding>,
) -> Result<(), String> {
    let path = root.join(REVIEW);
    let record = if file(&path)? { read(&path, TEXT_LIMIT)?.parse::<toml::Table>().ok() } else { None };
    let Some(table) = record else {
        findings.push(Finding::new(REVIEW, "review_missing"));
        return Ok(());
    };
    let field = |key: &str| table.get(key).and_then(toml::Value::as_str);
    let date = match table.get("date") {
        Some(toml::Value::String(s)) => is_date(s),
        Some(toml::Value::Datetime(d)) => is_date(&d.to_string()),
        _ => false,
    };
    let reviewer = field("reviewer").unwrap_or_default().trim();
    if !date || reviewer.is_empty() || field("captions_sha256").is_none() || field("transcript_sha256").is_none() {
        findings.push(Finding::new(REVIEW, "review_missing"));
    }
    if !reviewer.is_empty() {
        if reviewer.to_lowercase() == author.to_lowercase() {
            findings.push(Finding::new(REVIEW, "self_review"));
        }
        if !roster.lines().any(|s| s.trim().eq_ignore_ascii_case(reviewer)) {
            findings.push(Finding::new(REVIEW, "unknown_reviewer"));
        }
    }
    for (key, content) in [("captions_sha256", captions), ("transcript_sha256", transcript)] {
        if field(key).is_some_and(|value| digest(value) != Some(hash_bytes(content.as_bytes()))) {
            findings.push(Finding::new(REVIEW, "review_digest_mismatch"));
        }
    }
    Ok(())
}

pub(crate) fn check(
    root: &Path,
    length: Option<u64>,
    roster: &Path,
    author: &str,
    findings: &mut Vec<Finding>,
) -> Result<(), String> {
    let captions = read(&root.join(VTT), TEXT_LIMIT)?;
    let transcript = read(&root.join(TRANSCRIPT), TEXT_LIMIT)?;
    let roster = read(roster, TEXT_LIMIT)?;
    validate(&captions, &transcript, length, findings)?;
    review(root, &roster, author, &captions, &transcript, findings)
}
