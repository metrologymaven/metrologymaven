//! CSV aggregation with small-cell suppression. Raw values never enter diagnostics.
use super::def::{self, Question, Survey};
use crate::{
    channels::{self, date, field, id_ok, Check},
    cli_util::Args,
    moderation::{self, Date, Stamp},
};
use fid_canon::CValue;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

const MAX_EXPORT: u64 = 100 * 1024 * 1024;
const MAX_FIELD: usize = 1024 * 1024;
type Counts = BTreeMap<String, u32>;
type Merges = BTreeMap<String, String>;

/// Strict UTF-8 CSV. Keep at most one row, including quoted multiline fields.
fn row(input: &mut &str, max: usize) -> Result<Vec<String>, String> {
    let mut fields = Vec::new();
    loop {
        if fields.len() >= max {
            return Err("export_parse extra column".into());
        }
        let mut field = String::new();
        if let Some(mut rest) = input.strip_prefix('"') {
            loop {
                let (part, after) = rest.split_once('"').ok_or("export_parse unterminated quote")?;
                if field.len() + part.len() > MAX_FIELD {
                    return Err("export_parse field too large".into());
                }
                field.push_str(part);
                if let Some(next) = after.strip_prefix('"') {
                    field.push('"');
                    rest = next;
                } else {
                    *input = after;
                    break;
                }
            }
        } else {
            let len = input.find([',', '\r', '\n']).unwrap_or(input.len());
            let (part, after) = input.split_at(len);
            if len > MAX_FIELD || part.contains('"') {
                return Err("export_parse field".into());
            }
            field.push_str(part);
            *input = after;
        }
        fields.push(field);
        if let Some(next) = input.strip_prefix(',') {
            *input = next;
            continue;
        }
        if input.is_empty() {
            break;
        }
        *input =
            input.strip_prefix("\r\n").or_else(|| input.strip_prefix(['\n', '\r'])).ok_or("export_parse delimiter")?;
        break;
    }
    Ok(fields)
}

fn count(q: &Question, answer: &str, cells: &mut Counts, merge: &Merges) -> Result<(), String> {
    if answer.trim().is_empty() {
        if q.required {
            return Err("export_parse required answer".into());
        }
        return Ok(());
    }
    if !matches!(q.kind.as_str(), "multi" | "single" | "scale" | "number") {
        return Ok(());
    }
    if q.kind == "number" && q.options.is_empty() {
        return if answer.trim().parse::<f64>().is_ok_and(f64::is_finite) {
            Ok(())
        } else {
            Err("export_parse number".into())
        };
    }
    let mut counted = BTreeSet::new();
    for (i, value) in answer.split(';').map(str::trim).enumerate() {
        if (i > 0 && q.kind != "multi") || !q.options.contains(value) {
            return Err("export_parse option".into());
        }
        let dest = merge.get(value).map(String::as_str).unwrap_or(value);
        if counted.insert(dest) {
            if let Some(n) = cells.get_mut(dest) {
                *n += 1;
            }
        }
    }
    Ok(())
}

/// Recount from the same bounded buffer after choosing merges. A respondent who
/// chose both members of a merged multi-select group contributes exactly once.
fn tally(survey: &Survey, mut csv: &str, merges: &[Merges]) -> Result<(u32, Vec<Counts>), String> {
    let cols = row(&mut csv, survey.questions.len() + 1)?;
    let mut seen = BTreeSet::new();
    let mut indices = Vec::new();
    for name in cols {
        let index = survey.questions.iter().position(|q| q.id == name).ok_or("question_unknown")?;
        if !seen.insert(index) {
            return Err("export_parse duplicate column".into());
        }
        indices.push(index);
    }
    if indices.len() != survey.questions.len() {
        return Err("export_parse missing question".into());
    }
    let mut totals: Vec<Counts> = survey
        .questions
        .iter()
        .zip(merges)
        .map(|(q, m)| q.cells.iter().filter(|k| !m.contains_key(*k)).map(|key| (key.clone(), 0)).collect())
        .collect();
    let mut n = 0;
    while !csv.is_empty() {
        let fields = row(&mut csv, indices.len())?;
        if fields.len() != indices.len() {
            return Err("export_parse missing column".into());
        }
        for (&index, answer) in indices.iter().zip(fields) {
            // All three slices have one entry per definition, indexed by the header permutation.
            count(&survey.questions[index], &answer, &mut totals[index], &merges[index])?;
        }
        n += 1; // Each record consumes at least one byte of the 100 MiB input.
    }
    Ok((n, totals))
}

fn suppress(cells: Counts, min: u32) -> CValue {
    let secondary = if cells.values().filter(|&&n| n < min).count() == 1 {
        cells.iter().filter(|(_, n)| **n >= min).min_by_key(|(_, n)| **n).map(|(name, _)| name.clone())
    } else {
        None
    };
    CValue::Obj(
        cells
            .into_iter()
            .map(|(key, n)| {
                let shown = if n < min || secondary.as_ref() == Some(&key) {
                    CValue::Str(format!("<{min}"))
                } else {
                    CValue::Num(n.into())
                };
                (key, shown)
            })
            .collect(),
    )
}

fn summary(survey: &Survey, csv: &str, min: u32) -> Result<Vec<u8>, String> {
    let csv = csv.strip_prefix('\u{feff}').unwrap_or(csv);
    let mut merges = vec![Merges::new(); survey.questions.len()];
    let (n, mut counts) = tally(survey, csv, &merges)?;
    for ((q, cells), active) in survey.questions.iter().zip(&counts).zip(&mut merges) {
        for (from, to) in &q.merge {
            if cells.get(from).is_some_and(|n| *n < min) {
                active.insert(from.clone(), to.clone());
            }
        }
    }
    if merges.iter().any(|m| !m.is_empty()) {
        counts = tally(survey, csv, &merges)?.1;
    }
    let mut questions = BTreeMap::new();
    for (q, cells) in survey.questions.iter().zip(counts) {
        if !cells.is_empty() {
            let group = CValue::Obj(BTreeMap::from([("cells".into(), suppress(cells, min))]));
            questions.insert(q.id.clone(), group);
        }
    }
    fid_canon::to_canonical_bytes(&CValue::Obj(BTreeMap::from([
        ("survey_id".into(), CValue::Str(survey.id.clone())),
        ("respondents".into(), CValue::Num(n.into())),
        ("questions".into(), CValue::Obj(questions)),
    ])))
    .map_err(|e| e.to_string())
}

fn guard(raw: &Path, root: Option<&str>, out: &Path) -> Result<(), String> {
    let root = root.map(Into::into).or_else(moderation::git_toplevel);
    moderation::guard(raw, root.as_deref()).map_err(|e| match e {
        moderation::ModError::LogInRepo { .. } => "raw_in_repo".to_owned(),
        _ => "export_parse path".into(),
    })?;
    let resolved = raw.canonicalize().map_err(|_| "export_parse path")?;
    // Also catch a second checkout, even if the caller ran the tool outside Git.
    for ancestor in resolved.ancestors().skip(1) {
        if ancestor.join(".git").try_exists().map_err(|_| "export_parse path")? {
            return Err("raw_in_repo".into());
        }
    }
    if out.canonicalize().is_ok_and(|p| p == resolved) {
        return Err("export_parse raw output collision".into());
    }
    Ok(())
}

pub(crate) fn aggregate(args: &[String]) -> Check {
    let a = Args::parse(args, &["--survey", "--raw", "--out", "--min-cell", "--repo-root"], &[], &[])?;
    let raw = Path::new(a.required("--raw")?);
    let out = Path::new(a.required("--out")?);
    guard(raw, a.get("--repo-root"), out)?;
    let min = a.get("--min-cell").unwrap_or("10").parse::<u32>().ok().filter(|n| *n > 0).ok_or("invalid --min-cell")?;
    let (survey, findings) = def::load(a.required("--survey")?, None)?;
    if findings.is_empty() {
        let text = channels::read(raw, MAX_EXPORT).map_err(|_| "export_parse unreadable or oversized")?;
        channels::publish(out, &summary(&survey, &text, min)?)?;
    }
    Ok(findings)
}

fn day(d: Date) -> Result<i64, String> {
    Stamp::parse(&format!("{:04}-{:02}-{:02}T00:00:00Z", d.year, d.month, d.day))
        .map(|t| t.secs / 86400)
        .ok_or_else(|| "parse date".into())
}

pub(crate) fn retention(args: &[String]) -> Check {
    let a = Args::parse(args, &["--deletions", "--today"], &["--json"], &[])?;
    let today = Date::parse(a.required("--today")?).ok_or("parse --today")?;
    let data = channels::table(a.required("--deletions")?)?;
    let mut findings = Vec::new();
    let mut ids = BTreeSet::new();
    for row in data.get("survey").and_then(toml::Value::as_array).ok_or("parse survey")? {
        let r = row.as_table().ok_or("parse survey")?;
        let id = field(r, "id");
        let closed = date(r, "closed_on")?;
        let planned = date(r, "planned_deletion")?;
        let days = day(planned)? - day(closed)?;
        if !id_ok(id)
            || !ids.insert(id)
            || days <= 0
            || r.get("retention_days").is_some_and(|v| v.as_integer() != Some(days))
        {
            return Err(format!("parse deletion record {id}"));
        }
        if r.contains_key("deleted_on") {
            let deleted = date(r, "deleted_on")?;
            if field(r, "deleted_by").is_empty() || deleted < closed || deleted > today {
                return Err(format!("parse deletion evidence {id}"));
            }
        } else if r.contains_key("deleted_by") {
            return Err(format!("parse deleted_on {id}"));
        } else if today > planned {
            findings.push(format!("deletion_overdue {id}"));
        }
    }
    Ok(findings)
}
