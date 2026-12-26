//! ECO.PARITY.STATUS. A command-bearing row belongs to the apps enabling its
//! namespace. The prefix map covers only rows with no command information.

use super::{cell, number, obj, parse, percent, text, Seed, Trace};
use fid_canon::CValue;
use std::collections::{BTreeMap, BTreeSet};

type Object = BTreeMap<String, CValue>;
type PrefixMap = BTreeMap<String, BTreeSet<String>>;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Gap<'a> {
    Seed(&'a str),
    Note { node: &'a str, description: &'a str },
}

struct App<'a> {
    status: &'a str,
    scope: Option<&'a str>,
    namespaces: BTreeSet<&'a str>,
    gaps: BTreeSet<Gap<'a>>,
}

fn plain(s: &str, limit: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= limit && !s.chars().any(char::is_control)
}

fn dotted(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_uppercase())
        && s.split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
}

fn gap(value: &CValue) -> Result<Gap<'_>, String> {
    if let CValue::Obj(row) = value {
        match (row.get("seed"), row.get("node"), row.get("text")) {
            (Some(CValue::Str(id)), None, None) if row.len() == 1 && id.contains('.') && dotted(id) => {
                return Ok(Gap::Seed(id));
            }
            (None, Some(CValue::Str(node)), Some(CValue::Str(description)))
                if row.len() == 2 && dotted(node) && plain(description, 500) =>
            {
                return Ok(Gap::Note { node, description });
            }
            _ => {}
        }
    }
    Err("invalid known_gaps entry".into())
}

fn app(row: &Object) -> Result<App<'_>, String> {
    match row.get("manifest") {
        Some(CValue::Bool(false)) => {
            return Ok(App { status: "planned", scope: None, namespaces: BTreeSet::new(), gaps: BTreeSet::new() });
        }
        Some(CValue::Bool(true)) => {}
        _ => return Err("manifest must be a boolean".into()),
    }
    let status = match row.get("status") {
        Some(CValue::Str(s)) if matches!(s.as_str(), "alpha" | "beta" | "stable") => s.as_str(),
        _ => return Err("invalid app status".into()),
    };
    let scope = match row.get("status_scope") {
        Some(CValue::Str(s)) if plain(s, 120) => Some(s.as_str()),
        Some(CValue::Null) | None if status == "stable" => None,
        _ => return Err("invalid status_scope".into()),
    };
    let (Some(CValue::Arr(names)), Some(CValue::Arr(gaps))) = (row.get("namespaces"), row.get("known_gaps")) else {
        return Err("namespaces and known_gaps must be arrays".into());
    };
    let mut namespaces = BTreeSet::new();
    for name in names {
        let CValue::Str(ns) = name else { return Err("namespace must be a string".into()) };
        if ns.is_empty()
            || !ns.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            || !namespaces.insert(ns.as_str())
        {
            return Err("invalid or duplicate namespace".into());
        }
    }
    let gaps = gaps.iter().map(gap).collect::<Result<_, _>>()?;
    Ok(App { status, scope, namespaces, gaps })
}

fn check_version(fields: &Object, header: bool) -> Result<(), String> {
    // The v1 exporter has no explicit schema tag. Its header.version is
    // the version of the generator, which changes independently of the schema.
    for key in ["schema_version", "schema", "format", "version"] {
        if header && key == "version" && fields.contains_key("generator") {
            continue;
        }
        if let Some(value) = fields.get(key) {
            if value != &number(1) && !matches!(value, CValue::Str(s) if s == "1" || s == "apps-status/1") {
                return Err("unsupported apps-status schema version".into());
            }
        }
    }
    Ok(())
}

fn applications(root: &CValue) -> Result<BTreeMap<&str, App<'_>>, String> {
    let CValue::Obj(fields) = root else { return Err("apps-status must be an object".into()) };
    check_version(fields, false)?;
    if let Some(header) = fields.get("header") {
        let CValue::Obj(meta) = header else { return Err("invalid apps-status header".into()) };
        check_version(meta, true)?;
    }
    let Some(CValue::Arr(rows)) = fields.get("apps") else { return Err("apps must be an array".into()) };
    let mut apps = BTreeMap::new();
    for row in rows {
        let CValue::Obj(fields) = row else { return Err("app must be an object".into()) };
        let Some(CValue::Str(id)) = fields.get("id") else { return Err("missing app id".into()) };
        if !(2..=16).contains(&id.len())
            || !id.starts_with(|c: char| c.is_ascii_lowercase())
            || !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err("invalid app id".into());
        }
        if apps.insert(id.as_str(), app(fields)?).is_some() {
            return Err(format!("duplicate app {id}"));
        }
    }
    Ok(apps)
}

fn prefixes(bytes: &[u8], apps: &BTreeMap<&str, App<'_>>) -> Result<PrefixMap, String> {
    let toml = std::str::from_utf8(bytes).map_err(|_| "scope map must be UTF-8")?;
    let root = toml.parse::<toml::Table>().map_err(|_| "invalid scope map TOML")?;
    let Some(toml::Value::Table(map)) = root.get("prefix_map") else { return Err("missing prefix_map".into()) };
    let mut out = PrefixMap::new();
    for (prefix, value) in map {
        if !dotted(prefix) {
            return Err("invalid seed prefix".into());
        }
        let names = value.as_array().ok_or("prefix_map entries must be arrays")?;
        let mut selected = BTreeSet::new();
        for item in names {
            let name = item.as_str().ok_or("scope map app must be a string")?;
            if !apps.contains_key(name) || !selected.insert(name.to_owned()) {
                return Err(format!("unknown or duplicate app for {prefix}"));
            }
        }
        out.insert(prefix.clone(), selected);
    }
    Ok(out)
}

// Check the cross product before materializing any scoped rows, Markdown,
// missing rows or findings. Long IDs can appear twice per app in each report.
fn check_work(
    trace: &Trace,
    apps: &BTreeMap<&str, App<'_>>,
    max_rows: usize,
    max_lookups: usize,
) -> Result<(), String> {
    let active = apps.values().filter(|app| app.status != "planned").count();
    let gaps = apps.values().map(|app| app.gaps.len()).sum::<usize>();
    let pairs = active.saturating_mul(trace.seeds.len());
    if pairs.saturating_add(gaps).saturating_add(apps.len()) > max_rows {
        return Err("app/seed row limit exceeded".into());
    }
    let mut lookups = max_lookups;
    // A Markdown cell can expand a single '&' to five bytes. Include the
    // declarations as well as repeated seed IDs before building the reports.
    let mut bytes = fid_canon::MAX_INPUT_BYTES;
    for app in apps.values() {
        bytes = bytes.checked_sub(5 * app.scope.map_or(0, str::len)).ok_or("status scope too large")?;
        for gap in &app.gaps {
            let charge = match gap {
                Gap::Seed(id) => 2 * id.len(),
                Gap::Note { node, description } => node.len() + 5 * description.len(),
            };
            bytes = bytes.checked_sub(charge).ok_or("status gaps too large")?;
        }
    }
    for seed in &trace.seeds {
        let count = if seed.commands.is_empty() { seed.id.split('.').count() } else { seed.commands.len() };
        lookups = lookups.checked_sub(active.saturating_mul(count)).ok_or("app/seed lookup limit exceeded")?;
        if seed.state == "not-live" {
            bytes =
                bytes.checked_sub(active.saturating_mul(2 * 5 * seed.id.len())).ok_or("app/seed ID limit exceeded")?;
        }
    }
    Ok(())
}

fn in_scope(seed: &Seed, id: &str, app: &App<'_>, map: &PrefixMap) -> bool {
    if seed.state == "out-of-scope" {
        return false;
    }
    if !seed.commands.is_empty() {
        return seed
            .commands
            .iter()
            .any(|cmd| cmd.split(['.', '@']).next().is_some_and(|ns| app.namespaces.contains(ns)));
    }
    // Stop on the longest dotted prefix, even if it selects a different app.
    let mut prefix = seed.id.as_str();
    loop {
        if let Some(selected) = map.get(prefix) {
            return selected.contains(id);
        }
        let Some((parent, _)) = prefix.rsplit_once('.') else { return false };
        prefix = parent;
    }
}

fn details<'a>(
    id: &str,
    app: &App<'a>,
    scoped: &BTreeMap<&'a str, &'a Seed>,
    summary: &mut String,
    sections: &mut String,
) -> Result<(CValue, bool), String> {
    let mut findings = BTreeSet::new();
    let mut missing = Vec::new();
    let mut notes = String::new();
    for (&key, seed) in scoped {
        if seed.state == "live" {
            continue;
        }
        let reason = seed.reason.as_deref().ok_or("not-live row lacks a reason")?;
        if missing.is_empty() {
            notes.push_str("\n### Not live\n\n");
        }
        notes.push_str(&format!("- {} ({})\n", cell(key), cell(reason)));
        missing.push(obj([("id", text(key)), ("reason", text(reason))]));
        if !app.gaps.contains(&Gap::Seed(key)) {
            findings.insert(("GAP-UNDECLARED", Some(key)));
        }
    }
    if app.status == "stable" && !missing.is_empty() {
        findings.insert(("STABLE-WITH-GAPS", None));
    }
    let mut gaps = Vec::new();
    if !app.gaps.is_empty() {
        notes.push_str("\n### Declared gaps\n\n");
    }
    for &gap in &app.gaps {
        match gap {
            Gap::Seed(key) => {
                let code = match scoped.get(key) {
                    None => Some("GAP-OUT-OF-SCOPE"),
                    Some(seed) if seed.state == "live" => Some("GAP-LIVE"),
                    _ => None,
                };
                if let Some(code) = code {
                    findings.insert((code, Some(key)));
                }
                notes.push_str(&format!("- {}\n", cell(key)));
                gaps.push(obj([("seed", text(key))]));
            }
            Gap::Note { node, description } => {
                notes.push_str(&format!("- {} ({})\n", cell(description), cell(node)));
                gaps.push(obj([("node", text(node)), ("text", text(description))]));
            }
        }
    }
    let mut issues = Vec::new();
    if !findings.is_empty() {
        notes.push_str("\n### Findings\n\n");
    }
    for (code, seed) in findings {
        notes.push_str(&format!("- {code} {}\n", seed.map_or_else(|| id.to_owned(), cell)));
        issues.push(obj([("code", text(code)), ("seed", seed.map_or(CValue::Null, text))]));
    }
    if !notes.is_empty() {
        sections.push_str(&format!("\n## {id}\n{notes}"));
    }
    let live = scoped.len() - missing.len();
    let pct = percent(live, scoped.len());
    if app.status == "planned" {
        summary.push_str(&format!("| {id} | planned | — | — | — | — |\n"));
    } else {
        let scope = app.scope.map_or_else(|| "—".into(), cell);
        summary.push_str(&format!("| {id} | {} | {scope} | {live} | {} | {pct}% |\n", app.status, scoped.len()));
    }
    let flagged = !issues.is_empty();
    let row = obj([
        ("id", text(id)),
        ("status", text(app.status)),
        ("status_scope", app.scope.map_or(CValue::Null, text)),
        ("live", number(live)),
        ("in_scope", number(scoped.len())),
        ("pct", number(pct)),
        ("not_live", CValue::Arr(missing)),
        ("known_gaps", CValue::Arr(gaps)),
        ("findings", CValue::Arr(issues)),
    ]);
    Ok((row, flagged))
}

/// Build both representations from the same rows. Strict mode acts only after
/// the caller has published the pair of reports.
pub(super) fn render(trace: &Trace, apps_bytes: &[u8], scope_bytes: &[u8]) -> Result<(CValue, String, bool), String> {
    let root = parse(apps_bytes).map_err(|e| format!("invalid apps-status JSON ({e})"))?;
    let apps = applications(&root)?;
    check_work(trace, &apps, 100_000, 8_000_000)?;
    let map = prefixes(scope_bytes, &apps)?;
    let mut rows = Vec::new();
    let mut findings = false;
    let mut summary = String::from(
        "# App status\n\n| App | Status | Scope | Live | In scope | Coverage |\n| --- | --- | --- | ---: | ---: | ---: |\n",
    );
    let mut sections = String::new();
    for (id, app) in apps {
        let mut scoped = BTreeMap::new();
        if app.status != "planned" {
            for seed in trace.seeds.iter().filter(|s| in_scope(s, id, &app, &map)) {
                scoped.insert(seed.id.as_str(), seed);
            }
        }
        let (row, flagged) = details(id, &app, &scoped, &mut summary, &mut sections)?;
        rows.push(row);
        findings |= flagged;
    }
    summary.push_str(&sections);
    Ok((CValue::Arr(rows), summary, findings))
}

#[cfg(test)]
mod tests;
