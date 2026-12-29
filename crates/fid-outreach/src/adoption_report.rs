//! Deterministic quarterly reports (OUTR.COMM.REPORT). Only stored aggregate
//! inputs enter a report. The manifest is relative to their common root.
mod inputs;
use crate::{
    channels::{self, field, id_ok, prose, Check},
    cli_util::Args,
    moderation::{Date, Outcome, Quarter},
};
use fid_canon::CValue;
use inputs::Inputs;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use toml::Value;

type Object = BTreeMap<String, CValue>;

fn object(v: &CValue) -> Result<&Object, String> {
    if let CValue::Obj(o) = v {
        Ok(o)
    } else {
        Err("parse object".into())
    }
}
fn item<'a>(o: &'a Object, key: &str) -> Result<&'a CValue, String> {
    o.get(key).ok_or_else(|| format!("parse missing {key}"))
}
fn string<'a>(o: &'a Object, key: &str) -> Result<&'a str, String> {
    if let CValue::Str(s) = item(o, key)? {
        Ok(s)
    } else {
        Err(format!("parse {key}"))
    }
}
fn number(v: &CValue) -> Result<u64, String> {
    match v {
        CValue::Num(n) if (0.0..=9_007_199_254_740_991.).contains(n) && n.fract() == 0.0 => Ok(*n as u64),
        // METRIC.SNAP quotes u64 values above the exact JSON integer range.
        CValue::Str(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse().map_err(|_| "parse count".into())
        }
        _ => Err("parse count".into()),
    }
}
fn parse_json(text: &str) -> Result<CValue, String> {
    fid_canon::parse_with_limits(text.as_bytes(), 1024 * 1024, 20).map_err(|e| format!("parse {e}"))
}

fn snapshots(data: Option<String>, q: Quarter) -> Result<BTreeMap<String, String>, String> {
    let mut values = BTreeMap::new();
    let Some(data) = data else { return Ok(values) };
    let json = parse_json(&data)?;
    let top = object(&json)?;
    if string(top, "quarter")? != q.to_string() {
        return Err("parse snapshot quarter".into());
    }
    let CValue::Arr(rows) = item(top, "metrics")? else { return Err("parse metrics".into()) };
    for row in rows {
        let m = object(row)?;
        let id = string(m, "id")?;
        let value = match string(m, "status")? {
            "available" => number(item(m, "value")?)?.to_string(),
            "unavailable" => format!("unavailable ({})", prose(string(m, "reason")?)),
            _ => return Err("parse metric status".into()),
        };
        if !id_ok(id) || values.insert(id.to_owned(), value).is_some() {
            return Err("parse metric id".into());
        }
    }
    Ok(values)
}

fn index(q: Quarter) -> u32 {
    q.year * 4 + q.q - 1
}
fn quarter(n: u32) -> Quarter {
    Quarter { year: n / 4, q: n % 4 + 1 }
}

fn metrics(inputs: &mut Inputs, q: Quarter, body: &mut String) -> Result<(), String> {
    let text = inputs.read("defs", "")?.ok_or("input_missing defs")?;
    let defs = text.parse::<toml::Table>().map_err(|e| e.message().to_string())?;
    let metrics = defs
        .get("metric")
        .and_then(Value::as_array)
        .filter(|m| !m.is_empty() && m.len() <= 1024)
        .ok_or("parse metric")?;
    let mut lines =
        text.lines().enumerate().filter(|(_, l)| l.trim_start().starts_with("[[metric]]")).map(|(i, _)| i + 1);
    let mut quarters = Vec::new();
    body.push_str("\n## Metrics\n\n| Metric |");
    for n in index(q) - 3..=index(q) {
        let qtr = quarter(n);
        body.push_str(&format!(" {qtr} |"));
        quarters.push(snapshots(inputs.read("quarters", &format!("{qtr}.json"))?, qtr)?);
    }
    body.push_str("\n| --- | ---: | ---: | ---: | ---: |\n");
    let mut bias = String::from("\n## Known biases\n");
    let mut seen = BTreeSet::new();
    let link = inputs.name("defs")?.replace(' ', "%20");
    for metric in metrics {
        let t = metric.as_table().ok_or("parse metric")?;
        let id = field(t, "id");
        if !id_ok(id) || !seen.insert(id) || field(t, "title").is_empty() {
            return Err("parse metric definition".into());
        }
        let title = prose(field(t, "title"));
        let line = lines.next().map(|n| format!("#L{n}")).unwrap_or_default();
        body.push_str(&format!("| [{title}](../{link}{line}) |"));
        for values in &quarters {
            let shown = values.get(id).map(String::as_str).unwrap_or("unavailable (no_snapshot)");
            body.push_str(&format!(" {shown} |"));
        }
        body.push('\n');
        bias.push_str(&format!("\n### {title}\n\n"));
        for b in t.get("biases").and_then(Value::as_array).filter(|a| !a.is_empty()).ok_or("parse biases")? {
            bias.push_str(&format!("- {}\n", prose(b.as_str().filter(|b| !b.trim().is_empty()).ok_or("parse bias")?)));
        }
    }
    body.push_str(&bias);
    Ok(())
}

/// Only publish the aggregate schema. Never embed a raw JSON blob, a private
/// response column, or an arbitrary string supplied in place of a cell value.
fn surveys(inputs: &mut Inputs, q: Quarter, body: &mut String) -> Result<(), String> {
    body.push_str("\n## Surveys\n\n");
    let mut seen = BTreeSet::new();
    for path in inputs.surveys(q)? {
        let data = inputs.read("surveys", &path)?.ok_or("parse missing survey")?;
        let json = parse_json(&data)?;
        let survey = object(&json)?;
        let id = string(survey, "survey_id")?;
        if !id_ok(id) || !seen.insert(id.to_owned()) || survey.len() != 3 {
            return Err("parse survey aggregate".into());
        }
        let n = number(item(survey, "respondents")?)?;
        body.push_str(&format!("### {id}\n\n{n} respondents\n\n"));
        for (question, v) in object(item(survey, "questions")?)? {
            let entry = object(v)?;
            if !id_ok(question) || entry.len() != 1 {
                return Err("parse survey question".into());
            }
            body.push_str(&format!("**{question}**\n\n"));
            let cells = object(item(entry, "cells")?)?;
            // A single hidden option may be inferred from a total. Recheck imported aggregates.
            if cells.len() > 1 && cells.values().filter(|v| matches!(v, CValue::Str(_))).count() == 1 {
                return Err("parse survey complementary suppression".into());
            }
            for (label, value) in cells {
                let count = match value {
                    CValue::Str(s)
                        if s.starts_with('<')
                            && s.get(1..).is_some_and(|v| v.parse::<u32>().is_ok_and(|n| n >= 10)) =>
                    {
                        s.clone()
                    }
                    CValue::Num(_) if (10..=n).contains(&number(value)?) => number(value)?.to_string(),
                    _ => return Err("parse survey cell".into()),
                };
                body.push_str(&format!("- {} — {count}\n", prose(label)));
            }
            body.push('\n');
            if body.len() > 5 * 1024 * 1024 {
                return Err("report too large".into());
            }
        }
    }
    if seen.is_empty() {
        body.push_str("unavailable\n");
    }
    Ok(())
}

fn moderation(inputs: &mut Inputs, q: Quarter, body: &mut String) -> Result<(), String> {
    body.push_str("\n## Moderation\n\n");
    let Some(data) = inputs.read("moderation", &format!("{q}.json"))? else {
        body.push_str("unavailable\n");
        return Ok(());
    };
    let json = parse_json(&data)?;
    let stats = object(&json)?;
    if string(stats, "quarter")? != q.to_string() {
        return Err("parse moderation quarter".into());
    }
    let total = number(item(stats, "total")?)?;
    body.push_str(&format!("- Cases — {total}\n"));
    for (name, v) in object(item(stats, "by_outcome")?)? {
        if Outcome::parse(name).is_none() {
            return Err("parse moderation outcome".into());
        }
        body.push_str(&format!("- {} — {}\n", name.replace('_', " "), number(v)?));
    }
    let ack = object(item(stats, "ack_within_target")?)?;
    body.push_str(&format!(
        "- Acknowledged within {} hours — {} of {}\n",
        number(item(ack, "target_hours")?)?,
        number(item(ack, "count")?)?,
        number(item(ack, "total")?)?
    ));
    Ok(())
}

fn milestones(inputs: &mut Inputs, q: Quarter, body: &mut String) -> Result<(), String> {
    body.push_str("\n## Milestones\n\n");
    let mut notes = BTreeSet::new();
    if let Some(data) = inputs.read("milestones", "")? {
        let plan = data.parse::<toml::Table>().map_err(|e| e.message().to_string())?;
        for m in plan.get("milestone").and_then(Value::as_array).ok_or("parse milestone")? {
            let row = m.as_table().ok_or("parse milestone")?;
            let id = field(row, "id");
            if !id_ok(id) {
                return Err("parse milestone id".into());
            }
            let mut add = |d: Date, label: &str| {
                let when = d.quarter();
                if (index(q) - 3..=index(q)).contains(&index(when)) {
                    notes.insert(format!("- {when} · {:04}-{:02}-{:02} · {id} ({label})\n", d.year, d.month, d.day));
                }
            };
            if row.contains_key("target_date") {
                add(channels::date(row, "target_date")?, "target");
            }
            if let Some(a) = row.get("announced") {
                add(channels::date(a.as_table().ok_or("parse announced")?, "date")?, "announced");
            }
        }
    }
    if notes.is_empty() {
        body.push_str("unavailable\n");
    }
    for note in notes {
        body.push_str(&note);
    }
    Ok(())
}

fn generate(mut inputs: Inputs, q: Quarter) -> Result<(String, Vec<String>), String> {
    if index(q) < 7 {
        return Err("parse four reporting quarters required".into());
    }
    let mut body = format!("# Adoption report for {q}\n");
    metrics(&mut inputs, q, &mut body)?;
    surveys(&mut inputs, q, &mut body)?;
    moderation(&mut inputs, q, &mut body)?;
    milestones(&mut inputs, q, &mut body)?;
    let rules = inputs.rules()?;
    let page = inputs.header(q) + &body;
    let findings = channels::lint(&page, &rules)?;
    Ok((page, findings))
}

fn due(reports: &Path, today: Date) -> Check {
    let mut existing = BTreeSet::new();
    for (i, file) in fs::read_dir(reports).map_err(|e| e.to_string())?.enumerate() {
        if i >= 100_000 {
            return Err("too many reports".into());
        }
        let file = file.map_err(|e| e.to_string())?;
        let path = file.path();
        if path.extension().is_some_and(|s| s == "md")
            && file.file_type().map_err(|e| e.to_string())?.is_file()
            && let Some(q) = path.file_stem().and_then(|s| s.to_str()).and_then(Quarter::parse)
        {
            existing.insert(index(q));
        }
    }
    let Some(&start) = existing.first() else { return Ok(Vec::new()) };
    // Every quarter begins with a month of at least 30 days. The preceding
    // quarter becomes overdue on day 31, or the first day of the next month.
    let grace = (today.month - 1).is_multiple_of(3) && today.day <= 30;
    let end = index(today.quarter()) - u32::from(grace);
    Ok((start..end).filter(|n| !existing.contains(n)).map(|n| format!("report_overdue {}", quarter(n))).collect())
}

pub(crate) fn run(op: &str, args: &[String]) -> Check {
    match op {
        "due" => {
            let a = Args::parse(args, &["--today", "--reports"], &[], &[])?;
            due(Path::new(a.required("--reports")?), Date::parse(a.required("--today")?).ok_or("parse today")?)
        }
        "build" => {
            let a = Args::parse(
                args,
                &[
                    "--quarter",
                    "--defs",
                    "--quarters",
                    "--surveys",
                    "--moderation",
                    "--milestones",
                    "--lint-rules",
                    "--out",
                ],
                &[],
                &[],
            )?;
            let q = Quarter::parse(a.required("--quarter")?).ok_or("parse quarter")?;
            let dest = Path::new(a.required("--out")?).join(format!("{q}.md"));
            let (page, findings) = generate(Inputs::new(&a)?, q)?;
            if findings.is_empty() {
                channels::publish(&dest, page.as_bytes())?;
            }
            Ok(findings)
        }
        "regen-check" => {
            let a = Args::parse(args, &["--report", "--inputs-root"], &[], &[])?;
            let path = Path::new(a.required("--report")?);
            let page = channels::read(path, fid_vocab::claims::MAX_INPUT_BYTES)?;
            let q =
                path.file_stem().and_then(|s| s.to_str()).and_then(Quarter::parse).ok_or("parse report filename")?;
            let rebuilt = Inputs::restore(Path::new(a.required("--inputs-root")?), &page).and_then(|i| generate(i, q));
            match rebuilt {
                Ok((output, findings)) if output == page && findings.is_empty() => Ok(vec![]),
                Err(e) => Ok(vec![format!("regen_mismatch {q} {e}")]),
                _ => Ok(vec![format!("regen_mismatch {q}")]),
            }
        }
        _ => Err("expected adoption-report build, regen-check or due".into()),
    }
}
