//! Offline assessment and static checks of a saved survey page (OUTR.COMM.SURVEY.TOOL).
use crate::{
    channels::{self, field, Check},
    cli_util::Args,
    qa::a11y::html,
};
use regex::Regex;
use std::{collections::BTreeSet, path::Path};
use toml::Value;
use url::Url;

const CRITERIA: [&str; 7] = [
    "self_hosted",
    "no_ip_storage",
    "no_fingerprint",
    "no_third_party_cookies",
    "no_third_party_scripts",
    "raw_export",
    "deletion",
];

fn assess(file: &str, findings: &mut BTreeSet<String>) -> Result<(), String> {
    let t = channels::table(file)?;
    for k in ["tool", "version", "assessor"] {
        if field(&t, k).is_empty() {
            findings.insert(format!("criterion_missing {k}"));
        }
    }
    if channels::date(&t, "date").is_err() {
        findings.insert("criterion_missing date".into());
    }
    for k in CRITERIA {
        let criterion = t.get("criteria").and_then(|v| v.get(k)).and_then(Value::as_table);
        if let Some(c) = criterion {
            if field(c, "result") != "pass" {
                findings.insert(format!("criterion_failed {k}"));
            }
            if !field(c, "note").is_empty() && !field(c, "result").is_empty() {
                continue;
            }
        }
        findings.insert(format!("criterion_missing {k}"));
    }
    Ok(())
}

fn resource(origin: &Url, raw: &str, findings: &mut BTreeSet<String>) -> Result<(), String> {
    let value = raw.trim().replace("&colon;", ":").replace("&sol;", "/").replace("&Tab;", "").replace("&NewLine;", "");
    let u = origin.join(&value).map_err(|_| "parse resource URL")?;
    if u.origin() != origin.origin() || !matches!(u.scheme(), "http" | "https") {
        findings.insert(format!("third_party_resource {value}"));
    }
    Ok(())
}

fn fingerprinting(text: &str) -> bool {
    let s = text.to_ascii_lowercase();
    [
        "todataurl",
        "getimagedata",
        "webgl",
        "audiocontext",
        "document.fonts",
        "querylocalfonts",
        "fontfaceset",
        "useragentdata",
        "gethighentropyvalues",
        "navigator.fonts",
        "enumeratefonts",
    ]
    .iter()
    .any(|api| s.contains(api))
}

fn scan(form: &str, origin: &Url, findings: &mut BTreeSet<String>) -> Result<(), String> {
    // Limit the tokenizer's attribute and entity work as well as total input bytes.
    if form.matches(['=', '&']).count() > 16_384 {
        return Err("parse form too complex".into());
    }
    let doc = html::parse(form)?;
    let css_url =
        Regex::new(r#"(?i)(?:url\s*\(\s*(?:"([^"]*)"|'([^']*)'|([^)'"\s;]+))|@import\s*(?:"([^"]*)"|'([^']*)'))"#)
            .map_err(|e| e.to_string())?;
    let css = |style: &str, findings: &mut BTreeSet<String>| -> Result<(), String> {
        if style.contains('\\') {
            return Err("parse unsupported CSS escape".into());
        }
        for hit in css_url.captures_iter(style) {
            if let Some(url) = hit.iter().skip(1).flatten().next() {
                resource(origin, url.as_str(), findings)?;
            }
        }
        Ok(())
    };
    for (id, element) in doc.elements() {
        if element.name == "style" {
            css(&doc.text_content(id), findings)?;
        }
        let hidden = element.name == "input" && element.attr("type").is_some_and(|v| v.eq_ignore_ascii_case("hidden"));
        for (key, value) in &element.attrs {
            match key.as_str() {
                "src" | "href" | "action" | "formaction" | "poster" | "xlink:href" => {
                    resource(origin, value, findings)?
                }
                "srcset" | "imagesrcset" => {
                    for item in value.split(',') {
                        if let Some(url) = item.split_whitespace().next() {
                            resource(origin, url, findings)?;
                        }
                    }
                }
                "style" => css(value, findings)?,
                "srcdoc" => return Err("parse embedded HTML".into()),
                _ => {}
            }
            if (hidden || key.starts_with("on")) && fingerprinting(value) {
                findings.insert("fingerprinting_suspected".into());
            }
        }
    }
    // The shared HTML tokenizer intentionally drops inline script bodies. Scan
    // the saved source separately without evaluating scripts or fetching URLs.
    let scripts = Regex::new(r"(?is)<script\b[^>]*>(.*?)(?:</script\b|\z)").map_err(|e| e.to_string())?;
    if scripts.captures_iter(form).any(|m| m.get(1).is_some_and(|s| fingerprinting(s.as_str()))) {
        findings.insert("fingerprinting_suspected".into());
    }
    Ok(())
}

pub(crate) fn check(args: &[String]) -> Check {
    let a = Args::parse(args, &["--assessment", "--origin", "--form"], &["--json"], &[])?;
    let origin = Url::parse(a.required("--origin")?).map_err(|_| "parse origin")?;
    if !matches!(origin.scheme(), "http" | "https")
        || origin.host().is_none()
        || !origin.username().is_empty()
        || origin.password().is_some()
        || origin.path() != "/"
        || origin.query().is_some()
        || origin.fragment().is_some()
    {
        return Err("parse origin".into());
    }
    let mut findings = BTreeSet::new();
    assess(a.required("--assessment")?, &mut findings)?;
    let form = channels::read(Path::new(a.required("--form")?), 2 * 1024 * 1024)?;
    scan(&form, &origin, &mut findings)?;
    Ok(findings.into_iter().collect())
}
