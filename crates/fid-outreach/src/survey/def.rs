//! Survey definitions, announcements and the introduction respondents see first.
use crate::{
    channels::{self, field, id_ok, prose, Check, RULES},
    cli_util::Args,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use toml::{Table, Value};

pub(super) struct Survey {
    pub id: String,
    pub questions: Vec<Question>,
    page: String,
}

pub(super) struct Question {
    pub id: String,
    pub kind: String,
    pub required: bool,
    pub options: BTreeSet<String>,
    pub cells: BTreeSet<String>,
    pub merge: BTreeMap<String, String>,
}

fn strings(t: &Table, key: &str) -> Option<Vec<String>> {
    let a = t.get(key)?.as_array()?;
    if a.len() > 1024 {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for v in a {
        let s = v.as_str()?.trim();
        if s.is_empty() || s.len() > 512 || !seen.insert(s) {
            return None;
        }
        out.push(s.to_string());
    }
    Some(out)
}

fn question(q: &Table, page: &mut String, findings: &mut Vec<String>) -> Question {
    let id = field(q, "id");
    let kind = field(q, "kind");
    let required = q.get("required").and_then(Value::as_bool);
    for key in ["id", "text", "kind"] {
        if field(q, key).is_empty() {
            findings.push(format!("field_missing {key} {id}"));
        }
    }
    if !id_ok(id)
        || !matches!(kind, "single" | "multi" | "scale" | "number" | "free_text" | "email" | "name" | "organisation")
    {
        findings.push(format!("parse question {id}"));
    }
    if required.is_none() {
        findings.push(format!("field_missing required {id}"));
    }
    let may_identify = q.get("may_identify").map_or(Some(false), Value::as_bool);
    if may_identify.is_none() {
        findings.push(format!("parse may_identify {id}"));
    }
    let identifying = matches!(kind, "email" | "name" | "organisation") || may_identify == Some(true);
    if identifying && (required != Some(false) || field(q, "why").is_empty()) {
        findings.push(format!("identifying_question_required {id}"));
    }
    let options = strings(q, "options").unwrap_or_default();
    if (matches!(kind, "single" | "multi" | "scale") || q.contains_key("options")) && options.is_empty() {
        findings.push(format!("field_missing options {id}"));
    }
    if options.iter().any(|o| o.chars().any(char::is_control) || o.contains(';')) {
        findings.push(format!("parse options {id}"));
    }
    let chosen = match q.get("reportable") {
        Some(Value::Boolean(true)) => Some(options.clone()),
        Some(Value::Boolean(false)) => Some(Vec::new()),
        _ => strings(q, "reportable"),
    };
    if chosen.is_none() {
        findings.push(format!("field_missing reportable {id}"));
    }
    let cells: BTreeSet<_> = chosen.unwrap_or_default().into_iter().collect();
    if !cells.is_empty() || q.get("reportable").and_then(Value::as_bool) == Some(true) {
        if matches!(kind, "free_text" | "email" | "name" | "organisation") {
            findings.push(format!("free_text_reportable {id}"));
        } else if cells.is_empty() || !cells.iter().all(|c| options.contains(c)) {
            findings.push(format!("parse reportable {id}"));
        }
    }
    let mut merge = BTreeMap::new();
    if let Some(value) = q.get("merge_with") {
        if let Some(table) = value.as_table() {
            // Disjoint sources and destinations make the result independent of map order.
            for (src, v) in table {
                let dst = v.as_str().unwrap_or("");
                if !cells.contains(src) || !cells.contains(dst) || table.contains_key(dst) {
                    findings.push(format!("parse merge_with {id}"));
                    break;
                }
                merge.insert(src.clone(), dst.to_string());
            }
        } else {
            findings.push(format!("parse merge_with {id}"));
        }
    }
    let required = required == Some(true);
    let label = if required { "Required" } else { "Optional" };
    page.push_str(&format!("\n## {}\n\n{label}. ", prose(field(q, "text"))));
    page.push_str(match kind {
        "multi" => "Choose all that apply.",
        "single" | "scale" => "Choose one.",
        "number" => "Enter a number.",
        _ => "Enter your answer.",
    });
    if !field(q, "why").is_empty() {
        page.push_str(&format!(" {}", prose(field(q, "why"))));
    }
    page.push_str("\n\n");
    for opt in &options {
        page.push_str(&format!("- {}\n", prose(opt)));
    }
    Question { id: id.into(), kind: kind.into(), required, options: options.into_iter().collect(), cells, merge }
}

pub(super) fn load(file: &str, inventory: Option<&str>) -> Result<(Survey, Vec<String>), String> {
    let t = channels::table(file)?;
    let id = field(&t, "id");
    let mut findings = Vec::new();
    let readers = strings(&t, "raw_readers").unwrap_or_default();
    let targets = strings(&t, "announce_on").unwrap_or_default();
    let days = t.get("retention_days").and_then(Value::as_integer).unwrap_or(0);
    for (key, ok) in [
        ("id", id_ok(id)),
        ("purpose", !field(&t, "purpose").is_empty()),
        ("retention_days", days > 0),
        ("raw_readers", !readers.is_empty()),
        ("aggregate_publication", !field(&t, "aggregate_publication").is_empty()),
        ("announce_on", !targets.is_empty()),
    ] {
        if !ok {
            findings.push(format!("field_missing {key}"));
        }
    }
    let channels = inventory.map(channels::ids).transpose()?;
    for target in targets {
        if matches!(target.as_str(), "app" | "in_product")
            || !id_ok(&target)
            || (target != "website" && channels.as_ref().is_some_and(|set| !set.contains(&target)))
        {
            findings.push(format!("announce_target_invalid {target}"));
        }
    }
    let mut page=format!("**Purpose** {} Only {} may read individual responses. We delete raw responses within {days} days after the survey closes. We publish aggregate results in {}.\n",
        prose(field(&t,"purpose")),prose(&readers.join(", ")),prose(field(&t,"aggregate_publication")));
    let mut questions = Vec::new();
    let mut seen = BTreeSet::new();
    if let Some(entries) = t.get("question").and_then(Value::as_array) {
        if entries.len() > 256 {
            return Err("parse too many questions".into());
        }
        for entry in entries {
            let q = question(entry.as_table().ok_or("parse question")?, &mut page, &mut findings);
            if !seen.insert(q.id.clone()) {
                findings.push(format!("parse duplicate question {}", q.id));
            }
            questions.push(q);
        }
    }
    if questions.is_empty() {
        findings.push("field_missing question".into());
    }
    if findings.is_empty() {
        findings = channels::lint(&page, Path::new(RULES))?;
    }
    Ok((Survey { id: id.into(), questions, page }, findings))
}

pub(crate) fn run(op: &str, args: &[String]) -> Check {
    match op {
        "check" => {
            let a = Args::parse(args, &["--survey", "--channels"], &["--json"], &[])?;
            Ok(load(a.required("--survey")?, Some(a.required("--channels")?))?.1)
        }
        "render" => {
            let a = Args::parse(args, &["--survey", "--out"], &[], &[])?;
            let path = Path::new(a.required("--out")?);
            let (survey, findings) = load(a.required("--survey")?, None)?;
            if findings.is_empty() {
                channels::publish(path, survey.page.as_bytes())?;
            }
            Ok(findings)
        }
        _ => Err("expected survey-def check or render".into()),
    }
}
