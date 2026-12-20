//! Deterministic System Usability Scale summary (UX.RESEARCH.SUS).
//! Participant codes, task records and consent references stay out of the report.
mod t95;
use crate::review::guard::valid_date;
use crate::usab::{bytes, fields, issues, list, load, obj, sessions, tasks, text, Args, Fields, Result};
use fid_canon::CValue as V;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

const HISTORY: &str = "SUS-HISTORY-SCHEMA";
const DATE: &str = "USAB-SCHEMA date";

pub(crate) fn score(m: &Fields) -> Result<f64> {
    let items = list(m, "sus").map_err(|_| "SUS-ITEMS-COUNT")?;
    if items.len() != 10 {
        return Err("SUS-ITEMS-COUNT".into());
    }
    let mut sum = 0.;
    for (i, v) in items.iter().enumerate() {
        let V::Num(n) = v else { return Err("SUS-ITEM-RANGE".into()) };
        if !(1.0..=5.).contains(n) || n.fract() != 0. {
            return Err("SUS-ITEM-RANGE".into());
        }
        sum += if i % 2 == 0 { n - 1. } else { 5. - n };
    }
    Ok(sum * 2.5)
}

fn rounded(n: f64) -> f64 {
    (100. * n).round() / 100.
}
fn day(date: &str) -> Result<i32> {
    if !valid_date(date) {
        return Err(DATE.into());
    }
    // March-based year places leap day last.
    let mut parts = date.split('-').map(|s| s.parse::<i32>().map_err(|_| DATE));
    let mut y = parts.next().ok_or(DATE)??;
    let mut m = parts.next().ok_or(DATE)??;
    let d = parts.next().ok_or(DATE)??;
    if m < 3 {
        m += 12;
        y -= 1
    }
    Ok(365 * y + y / 4 - y / 100 + y / 400 + (153 * (m - 3) + 2) / 5 + d)
}
fn read_history(path: &Path) -> Result<BTreeMap<String, (String, f64)>> {
    let mut history = BTreeMap::new();
    if !path.try_exists().map_err(|_| "IO history")? {
        return Ok(history);
    }
    let data = load(path, HISTORY)?;
    let h = fields(&data)?;
    if text(h, "format")? != "sus-history@1" || h.len() != 2 {
        return Err(HISTORY.into());
    }
    let mut releases = BTreeSet::new();
    for item in list(h, "releases")? {
        let r = fields(item)?;
        let name = text(r, "release")?.to_owned();
        let date = text(r, "release_date")?.to_owned();
        let Some(V::Num(mean)) = r.get("mean") else { return Err(HISTORY.into()) };
        if r.len() != 3
            || !valid_date(&date)
            || !(0.0..=100.).contains(mean)
            || !releases.insert(name.clone())
            || history.insert(date, (name, *mean)).is_some()
        {
            return Err(HISTORY.into());
        }
    }
    Ok(history)
}
fn escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\')
        }
        out.push(c)
    }
    out
}
fn markdown_issues(rows: &[V]) -> Result<String> {
    let mut msg = String::new();
    for row in rows {
        let row = fields(row)?;
        let (Some(V::Num(level)), Some(V::Num(n))) = (row.get("severity"), row.get("affected")) else {
            return Err("USAB-SCHEMA issue".into());
        };
        let tracker = match row.get("tracker_ref") {
            Some(V::Str(s)) => escape(s),
            _ => "untracked".into(),
        };
        msg.push_str(&format!(
            "- Severity {level} · {} · {} · {n} affected · {} · {tracker}\n",
            escape(text(row, "id")?),
            escape(text(row, "title")?),
            escape(text(row, "node_id")?)
        ));
    }
    Ok(msg)
}

pub(crate) fn report(args: &Args) -> Result<(V, String)> {
    let dir = args.path("--sessions")?;
    let file = args.path("--history")?;
    let data = sessions(dir)?;
    let n = data.people.len();
    // A two-sided t interval needs at least one degree of freedom.
    if n < 2 {
        return Err("SUS-NO-SESSIONS".into());
    }
    let mut scores = Vec::new();
    let mut dates = BTreeSet::new();
    let mut release_day = "";
    let mut published = "";
    for m in data.people.values() {
        let r = text(m, "release_date")?;
        let p = text(m, "publication_date")?;
        let date = text(m, "session_date")?;
        if !valid_date(date) || !scores.is_empty() && (r != release_day || p != published) {
            return Err(DATE.into());
        }
        dates.insert(date);
        release_day = r;
        published = p;
        scores.push(score(m)?);
        tasks(m)?;
    }
    let late = day(published)? - day(release_day)? > 30;
    let mean = scores.iter().sum::<f64>() / n as f64;
    let df = n - 1;
    let variance = scores.iter().map(|s| (s - mean) * (s - mean)).sum::<f64>() / df as f64;
    let critical = t95::TABLE.get(df - 1).copied().unwrap_or(1.959963984540054);
    let margin = critical * (variance / n as f64).sqrt();
    let (lo, hi) = (rounded(mean - margin), rounded(mean + margin));
    let mut history = read_history(file).map_err(|_| HISTORY)?;
    if history.iter().any(|(d, (name, _))| (name == &data.release) != (d == release_day)) {
        return Err(HISTORY.into());
    }
    let previous = history.range(..release_day.to_owned()).next_back();
    let regression = previous.is_some_and(|(_, (_, prev))| prev - mean > 5.);
    let comparison = match previous {
        Some((_, (name, prev))) => format!("The previous release {} scored {prev:.2}.", escape(name)),
        None => "There is no earlier release on record.".to_owned(),
    };
    let notice = if regression { " Regression detected." } else { "" };
    let issue_log = match args.optional("--issues") {
        Some(path) => Some(load(path, "USAB-SCHEMA")?),
        None => data.issues.clone(),
    };
    let rows = issue_log.as_ref().map(|log| issues(log, &data)).transpose()?.unwrap_or_default();
    let mut md=format!("# System Usability Scale for {}\n\nThe mean was {:.2} across {n} participants (95% CI {lo:.2} to {hi:.2}).{notice} {comparison}\n\nReleased {release_day}. Published {published}. Sessions ran on {}.\n",escape(&data.release),rounded(mean),dates.iter().copied().collect::<Vec<_>>().join(", "));
    if late {
        md.push_str("\nSUS-LATE — publication was more than 30 days after release.\n");
    }
    if !rows.is_empty() {
        md.push_str("\n## Issues\n\n");
        md.push_str(&markdown_issues(&rows)?)
    }
    let result = obj([
        ("format", V::Str("sus-report@1".into())),
        ("release", V::Str(data.release.clone())),
        ("release_date", V::Str(release_day.into())),
        ("publication_date", V::Str(published.into())),
        ("session_dates", V::Arr(dates.into_iter().map(|d| V::Str(d.into())).collect())),
        ("mean", V::Num(rounded(mean))),
        ("n", V::Num(n as f64)),
        ("ci95", V::Arr(vec![V::Num(lo), V::Num(hi)])),
        ("regression", V::Bool(regression)),
        ("issues", V::Arr(rows)),
        ("warnings", V::Arr(if late { vec![V::Str("SUS-LATE".into())] } else { vec![] })),
    ]);
    if let Some(out) = args.optional("--out") {
        fs::create_dir_all(out).map_err(|_| "IO reports")?;
        fs::write(out.join("report.json"), bytes(&result)?).map_err(|_| "IO report.json")?;
        fs::write(out.join("report.md"), md.as_bytes()).map_err(|_| "IO report.md")?;
    }
    if args.write_history {
        history.insert(release_day.into(), (data.release, mean));
        let releases = history
            .into_iter()
            .map(|(d, (r, m))| obj([("release_date", V::Str(d)), ("release", V::Str(r)), ("mean", V::Num(m))]))
            .collect();
        let updated = obj([("format", V::Str("sus-history@1".into())), ("releases", V::Arr(releases))]);
        fs::write(file, bytes(&updated)?).map_err(|_| "IO history")?;
    }
    Ok((result, md))
}
