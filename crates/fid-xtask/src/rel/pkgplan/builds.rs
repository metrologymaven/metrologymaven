//! Validate the hand-off from the planner before considering any build successful.
//!
//! Each result JSON object names `os`, `arch`, `package` and `status`. A
//! `success` must also identify the planned release by `version` or the
//! versioned `file_name`. Every supplied identifier must agree with the plan.
//! Failed builds can predate file creation and need neither. Package metadata
//! and branding can be nested under `metadata` and `branding`. Diagnostic text
//! and status strings are build evidence only, never product copy.

use super::{entry, flag, flags, json, linked, read, required, string, text, write, Fields, MAX_ENTRIES, MAX_PLAN};
use crate::plat_matrix_tiers::Tier;
use crate::rel::version::{parse_version, Channel};
use fid_canon::CValue;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

pub(super) struct Plan<'a> {
    version: &'a str,
    internal: bool,
    expected: BTreeMap<String, (Tier, &'a str)>,
}

// D-039 preserves fid identifiers. Detect explicit placeholders rather than
// treating the CLI name or any of its binary prefixes as a retired brand.
fn placeholder_text(s: &str) -> bool {
    s.to_ascii_lowercase().contains("placeholder") || s.contains("{{FAMILY_NAME}}")
}

fn marker(value: &CValue) -> bool {
    match value {
        CValue::Str(s) => placeholder_text(s),
        CValue::Arr(items) => items.iter().any(marker),
        CValue::Obj(fields) => fields.iter().any(|(k, v)| {
            (matches!(k.as_str(), "placeholder" | "branding_placeholder") && *v == CValue::Bool(true)) || marker(v)
        }),
        _ => false,
    }
}

fn metadata_field(key: &str) -> bool {
    // Treat extensions (including OS-specific installer fields) as product
    // metadata by default. Plan rows are checked separately in validate.
    !matches!(
        key,
        "artefacts"
            | "status"
            | "reason"
            | "reasons"
            | "error"
            | "errors"
            | "message"
            | "messages"
            | "diagnostic"
            | "diagnostics"
            | "warning"
            | "warnings"
            | "notes"
            | "log"
            | "logs"
            | "stdout"
            | "stderr"
            | "evidence"
            | "build_evidence"
    )
}

fn metadata_marker(fields: &Fields) -> Result<bool, String> {
    let placeholder = flag(fields, "placeholder")?;
    let branding = flag(fields, "branding_placeholder")?;
    Ok(placeholder == Some(true)
        || branding == Some(true)
        || fields.iter().any(|(key, value)| metadata_field(key) && marker(value)))
}

fn toml_marker(value: &toml::Value) -> bool {
    match value {
        toml::Value::String(s) => placeholder_text(s),
        toml::Value::Array(items) => items.iter().any(toml_marker),
        toml::Value::Table(fields) => fields.iter().any(|(key, v)| {
            (matches!(key.as_str(), "placeholder" | "branding_placeholder") && v.as_bool() == Some(true))
                || toml_marker(v)
        }),
        _ => false,
    }
}

fn branding(path: &Path) -> Result<bool, String> {
    let bytes = read(path, 256 << 10)?;
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{') {
        let doc = json(&bytes)?;
        let CValue::Obj(ref fields) = doc else { return Err("invalid branding".into()) };
        let CValue::Obj(slot) = fields.get("branding").unwrap_or(&doc) else {
            return Err("invalid branding slot".into());
        };
        let placeholder = flag(slot, "placeholder")?;
        let internal = flag(slot, "internal")?;
        if placeholder.is_none() && internal.is_none() {
            return Err("missing branding flag".into());
        }
        return Ok(internal == Some(true) || metadata_marker(slot)?);
    }
    let doc: toml::Table = std::str::from_utf8(&bytes)
        .map_err(|_| "invalid branding encoding")?
        .parse()
        .map_err(|_| "invalid branding TOML")?;
    let slot = match doc.get("branding") {
        Some(v) => v.as_table().ok_or("invalid branding table")?,
        None => &doc,
    };
    let mut present = false;
    let mut internal = false;
    for key in ["placeholder", "internal"] {
        if let Some(value) = slot.get(key) {
            present = true;
            internal |= value.as_bool().ok_or("invalid branding flag")?;
        }
    }
    if !present {
        return Err("missing branding flag".into());
    }
    for key in ["name", "icon", "product"] {
        if let Some(value) = slot.get(key) {
            value.as_str().ok_or("invalid branding name")?;
        }
    }
    Ok(internal || slot.iter().any(|(key, value)| metadata_field(key) && toml_marker(value)))
}

/// Reconstruct the expected payload of every package. A gate may be called
/// directly, so it enforces the standalone verifier rule even without --check.
pub(super) fn validate(doc: &CValue) -> Result<Plan<'_>, String> {
    let CValue::Obj(fields) = doc else { return Err("invalid package plan".into()) };
    let version = string(fields, "version")?;
    parse_version(version).map_err(|_| "invalid plan version")?;
    if !fields.contains_key("branding_placeholder") {
        return Err("missing plan branding flag".into());
    }
    let mut internal = metadata_marker(fields)?;
    let Some(CValue::Arr(rows)) = fields.get("artefacts") else { return Err("missing artefacts".into()) };
    if rows.len() > MAX_ENTRIES {
        return Err("too many planned packages".into());
    }
    let mut expected = BTreeMap::new();
    let mut groups = BTreeMap::new();
    let mut previous = None;
    for row in rows {
        let CValue::Obj(r) = row else { return Err("invalid artefact".into()) };
        internal |= metadata_marker(r)?;
        let (os, arch, package) = (string(r, "os")?, string(r, "arch")?, string(r, "package")?);
        let tier = match string(r, "tier")? {
            "tier1" => Tier::Tier1,
            "tier2" => Tier::Tier2,
            _ => return Err("invalid plan tier".into()),
        };
        let wanted = entry(os, arch, package, tier, version)?;
        if package == "fid-verify" && ["contents", "assets"].iter().any(|&k| r.get(k) != wanted.get(k)) {
            return Err(format!("PLAN-VERIFY-CONTENTS {os}/{arch}/{package}"));
        }
        if wanted.iter().any(|(k, v)| r.get(k) != Some(v)) {
            return Err(format!("unexpected package fields for {os}/{arch}/{package}"));
        }
        let key = (os, arch, package);
        if previous.is_some_and(|prior| prior >= key) {
            return Err("duplicate or unsorted package".into());
        }
        previous = Some(key);
        let (group_tier, names) = groups.entry((os, arch)).or_insert((tier, Vec::new()));
        if *group_tier != tier {
            return Err("inconsistent tiers within one platform".into());
        }
        names.push(package);
        expected.insert(format!("{os}/{arch}/{package}"), (tier, string(r, "file_name")?));
    }
    if let Some((_, names)) = groups.values().next() {
        if !names.contains(&"fid") || !names.contains(&"fid-verify") || groups.values().any(|(_, n)| n != names) {
            return Err("incomplete package set".into());
        }
    }
    Ok(Plan { version, internal, expected })
}

fn evidence(dir: &Path, plan: &mut Plan<'_>) -> Result<BTreeMap<String, bool>, String> {
    let meta = fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
    if !meta.is_dir() || linked(&meta) {
        return Err("invalid results directory".into());
    }
    let mut paths = Vec::new();
    for (i, item) in fs::read_dir(dir).map_err(|e| e.to_string())?.enumerate() {
        if i >= MAX_ENTRIES {
            return Err("too many result files".into());
        }
        let path = item.map_err(|e| e.to_string())?.path();
        if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json")) {
            paths.push(path);
        }
    }
    paths.sort();
    let mut left = 64usize << 20;
    let mut results = BTreeMap::new();
    for path in paths {
        let bytes = read(&path, left.min(1 << 20))?;
        left -= bytes.len();
        let doc = json(&bytes)?;
        let CValue::Obj(ref fields) = doc else { return Err("invalid build result".into()) };
        let (os, arch, id) = (string(fields, "os")?, string(fields, "arch")?, string(fields, "package")?);
        if [os, arch, id].iter().any(|s| s.contains('/')) {
            return Err("invalid build identification".into());
        }
        let key = format!("{os}/{arch}/{id}");
        let (_, file) = plan.expected.get(&key).ok_or_else(|| format!("unplanned build {key}"))?;
        if (fields.contains_key("version") && string(fields, "version")? != plan.version)
            || (fields.contains_key("file_name") && string(fields, "file_name")? != *file)
        {
            return Err(format!("wrong package or version for {key}"));
        }
        let success = string(fields, "status")? == "success";
        if success && !fields.contains_key("version") && !fields.contains_key("file_name") {
            return Err(format!("successful build for {key} requires version or file_name"));
        }
        if results.insert(key, success).is_some() {
            return Err("duplicate build result".into());
        }
        plan.internal |= metadata_marker(fields)?;
    }
    Ok(results)
}

// Invalidate the previous verdict before reading input, without following a
// link at either output directory or removing unrelated package files.
fn clear_verdict(out: &Path, packages: &Path) -> Result<(), String> {
    for dir in [out, packages] {
        match fs::symlink_metadata(dir) {
            Ok(m) if m.is_dir() && !linked(&m) => {}
            Ok(_) => return Err("invalid package output directory".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.to_string()),
        }
    }
    crate::qual::input::remove_files(packages, &["gate.json"])
}

pub(super) fn run(args: &[String]) -> Result<bool, String> {
    let opts = flags(args, &["--plan", "--results", "--branding", "--channel", "--out"])?;
    let plan_file = Path::new(required(&opts, "--plan")?);
    let branding_file = Path::new(required(&opts, "--branding")?);
    let results_dir = Path::new(required(&opts, "--results")?);
    let channel = Channel::parse(required(&opts, "--channel")?).ok_or("invalid release channel")?;
    let out = Path::new(required(&opts, "--out")?);
    let packages = out.join("packages");
    clear_verdict(out, &packages)?;
    let doc = json(&read(plan_file, MAX_PLAN)?)?;
    let mut plan = validate(&doc)?;
    if plan.expected.is_empty() {
        return Err("cannot release an empty package plan".into());
    }
    plan.internal |= branding(branding_file)?;
    let results = evidence(results_dir, &mut plan)?;
    let mut blocked = Vec::new();
    let mut notes = Vec::new();
    for (key, (tier, _)) in &plan.expected {
        if results.get(key) != Some(&true) {
            if *tier == Tier::Tier1 {
                blocked.push(key.as_str());
            } else {
                notes.push(key.as_str());
            }
        }
    }
    if plan.internal && matches!(channel, Channel::Stable | Channel::Lts) {
        blocked.push("placeholder_name");
        blocked.sort();
    }
    let pass = blocked.is_empty();
    let report = CValue::Obj(Fields::from([
        ("verdict".into(), text(if pass { "pass" } else { "block" })),
        ("internal".into(), CValue::Bool(plan.internal)),
        ("blocked".into(), super::strings(&blocked)),
        ("notes".into(), super::strings(&notes)),
    ]));
    if out.exists() && linked(&fs::symlink_metadata(out).map_err(|e| e.to_string())?) {
        return Err("refusing linked output root".into());
    }
    write(&packages, "gate.json", &report)?;
    Ok(pass)
}
