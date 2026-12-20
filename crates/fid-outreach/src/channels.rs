//! Official community channels and the community CLI (OUTR.COMM.CHAN).
use crate::{
    adoption_report,
    cli_util::{self, Args},
    survey,
};
use fid_canon::CValue;
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::Path,
    process::ExitCode,
};
use toml::{Table, Value};
use url::Url;

pub(crate) type Check = Result<Vec<String>, String>;
pub(crate) const RULES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../fid-brand-lint/rules/claim-rules.toml");

pub(crate) fn read(path: &Path, limit: u64) -> Result<String, String> {
    let mut text = String::new();
    let file = fs::File::open(path).map_err(|e| format!("{} {e}", path.display()))?;
    file.take(limit + 1).read_to_string(&mut text).map_err(|e| e.to_string())?;
    if text.len() as u64 > limit {
        return Err(format!("input_too_large {}", path.display()));
    }
    Ok(text)
}

pub(crate) fn table(file: &str) -> Result<Table, String> {
    read(Path::new(file), 1024 * 1024)?.parse::<Table>().map_err(|e| format!("parse {}", e.message()))
}

pub(crate) fn field<'a>(t: &'a Table, key: &str) -> &'a str {
    t.get(key).and_then(Value::as_str).map(str::trim).unwrap_or("")
}

pub(crate) fn id_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 96 && s.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

pub(crate) fn date(t: &Table, key: &str) -> Result<crate::moderation::Date, String> {
    let raw = match t.get(key) {
        Some(Value::Datetime(d)) => d.to_string(),
        _ => field(t, key).to_owned(),
    };
    crate::moderation::Date::parse(&raw).ok_or_else(|| format!("parse {key}"))
}

/// Escape untrusted prose so it cannot insert raw HTML, table columns, links or lint suppressions.
pub(crate) fn prose(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            c if c.is_control() => out.push(' '),
            '\\' | '*' | '[' | ']' | '\x60' | '|' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

pub(crate) fn publish(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let write = || -> std::io::Result<()> {
        fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(bytes)?;
        temp.persist(path)?;
        Ok(())
    };
    write().map_err(|e| format!("write {} {e}", path.display()))
}

pub(crate) fn lint(page: &str, rules: &Path) -> Check {
    if page.len() as u64 > fid_vocab::claims::MAX_INPUT_BYTES {
        return Err("input_too_large page".into());
    }
    let report = cli_util::lint("community.md", page, rules, &[])?;
    Ok(if report.error_count() == 0 { Vec::new() } else { vec![format!("lint_failed {}", report.to_text())] })
}

fn valid_url(text: &str, contact: bool) -> bool {
    !text.chars().any(|c| c.is_whitespace() || c.is_control() || "<>\\\x60".contains(c))
        && Url::parse(text).is_ok_and(|u| {
            (matches!(u.scheme(), "https" | "http")
                && u.host().is_some()
                && u.username().is_empty()
                && u.password().is_none())
                || (contact && u.scheme() == "mailto" && !u.path().is_empty())
        })
}

fn inventory(file: &str) -> Result<Vec<Table>, String> {
    let mut t = table(file).map_err(|e| format!("inventory_parse {e}"))?;
    let rows = match t.remove("channel") {
        Some(Value::Array(rows)) if rows.len() <= 1024 => rows,
        None if t.is_empty() => vec![],
        _ => return Err("inventory_parse channel".into()),
    };
    rows.into_iter()
        .map(|r| match r {
            Value::Table(t) => Ok(t),
            _ => Err("inventory_parse channel".into()),
        })
        .collect()
}

/// Only IDs are needed when validating the announcement destinations of a survey.
pub(crate) fn ids(file: &str) -> Result<std::collections::BTreeSet<String>, String> {
    let mut ids = std::collections::BTreeSet::new();
    for row in inventory(file)? {
        let id = field(&row, "id");
        if !id_ok(id) || !ids.insert(id.to_owned()) {
            return Err("inventory_parse id".into());
        }
    }
    Ok(ids)
}

fn check(rows: &[Table]) -> Vec<String> {
    let mut findings = Vec::new();
    let mut tracking = BTreeMap::new();
    for (n, row) in rows.iter().enumerate() {
        let get = |key| field(row, key);
        let id = get("id");
        let label = if id_ok(id) { id.to_owned() } else { format!("#{}", n + 1) };
        if !id.is_empty() && !id_ok(id) {
            findings.push(format!("inventory_parse id {label}"));
        }
        if tracking.insert(id, get("provider_tracking")).is_some() && !id.is_empty() {
            findings.push(format!("duplicate_id {label}"));
        }
        for key in [
            "id",
            "kind",
            "purpose",
            "provider",
            "url",
            "moderation_rules",
            "abuse_report",
            "public_archive",
            "provider_tracking",
        ] {
            let val = get(key);
            if val.is_empty() {
                findings.push(format!("field_missing {key} {label}"));
                continue;
            }
            let valid = match key {
                "kind" => matches!(val, "forum" | "chat" | "tracker" | "mailing_list" | "other"),
                "provider_tracking" => matches!(val, "none" | "can_disable" | "cannot_disable"),
                "url" | "moderation_rules" => valid_url(val, false),
                "abuse_report" => valid_url(val, true),
                "public_archive" => val == "none" || valid_url(val, false),
                _ => true,
            };
            if !valid {
                findings.push(format!("inventory_parse {key} {label}"));
            }
        }
        for key in ["readable_without_account", "self_hosted", "data_export"] {
            if row.get(key).and_then(Value::as_bool).is_none() {
                findings.push(format!("field_missing {key} {label}"));
            }
        }
        if row.get("readable_without_account").and_then(Value::as_bool) == Some(false)
            && !valid_url(get("public_archive"), false)
        {
            findings.push(format!("not_publicly_readable {label}"));
        }
    }
    for row in rows {
        let id = field(row, "id");
        let alt = field(row, "alternative");
        let target = tracking.get(alt).copied();
        if row.contains_key("alternative") && (target.is_none() || alt == id || alt.is_empty()) {
            findings.push(format!("alternative_unknown {alt} {id}"));
        }
        if (field(row, "provider_tracking") == "cannot_disable" || !alt.is_empty()) && target != Some("none") {
            findings.push(format!("no_tracker_free_alternative {id}"));
        }
    }
    findings
}

fn render(rows: &[Table]) -> String {
    let mut page = String::from("+++\ntitle = \"Community channels\"\n+++\n\n# Community channels\n");
    if rows.is_empty() {
        page.push_str("\nNo official channels are listed yet.\n");
    }
    for row in rows {
        let get = |key| field(row, key);
        page.push_str(&format!(
            "\n## {} ({})\n\n{}\n\n- Visit <{}>\n- Moderation rules <{}>\n- Report abuse via <{}>\n",
            get("id"),
            prose(get("provider")),
            prose(get("purpose")),
            get("url"),
            get("moderation_rules"),
            get("abuse_report")
        ));
        if get("public_archive") != "none" {
            page.push_str(&format!("- Public archive <{}>\n", get("public_archive")));
        }
        page.push_str(match get("provider_tracking") {
            "cannot_disable" => "- The provider tracks members. You cannot turn tracking off.",
            "can_disable" => "- The provider tracks members. You can turn tracking off.",
            _ => "- The provider does not track members.",
        });
        if !get("alternative").is_empty() {
            page.push_str(&format!(" Use {} to avoid tracking.", get("alternative")));
        }
        page.push('\n');
    }
    page
}

fn run(cmd: &str, args: &[String]) -> Check {
    if cmd == "survey-agg" {
        return survey::agg::aggregate(args);
    }
    let (first, rest) = args.split_first().ok_or("missing input or subcommand")?;
    match cmd {
        "chan-check" | "chan-render" => {
            let output = if cmd == "chan-render" {
                let opts = Args::parse(rest, &["--out"], &[], &[])?;
                Some(opts.required("--out")?.to_owned())
            } else {
                Args::parse(rest, &[], &["--json"], &[])?;
                None
            };
            let rows = inventory(first)?;
            let mut findings = check(&rows);
            if findings.is_empty() {
                let page = render(&rows);
                findings = lint(&page, Path::new(RULES))?;
                if let Some(path) = output.filter(|_| findings.is_empty()) {
                    publish(Path::new(&path), page.as_bytes())?;
                }
            }
            Ok(findings)
        }
        "survey-def" => survey::def::run(first, rest),
        "survey-tool" if first == "check" => survey::tool::check(rest),
        "survey-retention" if first == "check" => survey::agg::retention(rest),
        "adoption-report" => adoption_report::run(first, rest),
        _ => Err("unknown community command".into()),
    }
}

pub fn cli(cmd: &str, args: &[String]) -> ExitCode {
    let (code, messages) = match run(cmd, args) {
        Ok(v) => (u8::from(!v.is_empty()), v),
        Err(e) => (2, vec![e]),
    };
    let written = if args.iter().any(|s| s == "--json") {
        let value = CValue::Obj(BTreeMap::from([
            ("exit_code".into(), CValue::Num(code as f64)),
            ("findings".into(), CValue::Arr(messages.into_iter().map(CValue::Str).collect())),
        ]));
        let Ok(mut bytes) = fid_canon::to_canonical_bytes(&value) else { return ExitCode::from(2) };
        bytes.push(b'\n');
        std::io::stdout().lock().write_all(&bytes)
    } else if code != 0 {
        writeln!(std::io::stderr().lock(), "{}", messages.join("\n"))
    } else {
        Ok(())
    };
    ExitCode::from(if written.is_err() { 2 } else { code })
}
