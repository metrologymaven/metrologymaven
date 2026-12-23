//! Validate the hand-off from the planner before considering any build successful.
//!
//! Each result JSON object names `os`, `arch`, `package` and `status`. A
//! `success` must also identify the planned release by `version` or the
//! versioned `file_name`, and give the SHA-256 of every file it made in `files`,
//! the planned one and its variants (`.deb`, `.rpm`, `.zip`) among them. The gate compares them with the files in
//! `--packages`, the ones to be released: a package that was made anew or
//! changed after its build is refused (`PKG-CHANGED`). What else is in that
//! folder, a link or a file that no successful build names, blocks the release.
//! Every supplied identifier must agree with the plan.
//! Failed builds can predate file creation and need neither. Package metadata
//! and branding can be nested under `metadata` and `branding`. Diagnostic text
//! and status strings are build evidence only, never product copy.

use super::{entry, flag, flags, json, linked, read, required, string, text, write, Fields, MAX_ENTRIES, MAX_PLAN};
use crate::plat_matrix_tiers::Tier;
use crate::rel::channel::with_variants;
use crate::rel::sums::{hash_file, is_valid_name};
use crate::rel::version::{parse_version, Channel};
use fid_canon::CValue;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// Most entries in the folder of the packages.
const MAX_FILES: usize = 4 * MAX_ENTRIES;

pub(super) struct Plan<'a> {
    version: &'a str,
    internal: bool,
    expected: BTreeMap<String, Expected<'a>>,
}

struct Expected<'a> {
    tier: Tier,
    file: &'a str,
    /// `file` and its variants.
    files: Vec<String>,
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
    matches!(
        key,
        "metadata"
            | "package_metadata"
            | "branding"
            | "name"
            | "product"
            | "product_name"
            | "icon"
            | "colours"
            | "description"
            | "display_name"
            | "installer_ui"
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
        let file = string(r, "file_name")?;
        let files = with_variants(os, string(r, "kind")?, file);
        expected.insert(format!("{os}/{arch}/{package}"), Expected { tier, file, files });
    }
    if let Some((_, names)) = groups.values().next() {
        if !names.contains(&"fid") || !names.contains(&"fid-verify") || groups.values().any(|(_, n)| n != names) {
            return Err("incomplete package set".into());
        }
    }
    Ok(Plan { version, internal, expected })
}

/// The files of a successful build are the ones in `packages`, byte for byte.
/// Their names go into `named`.
fn unchanged(
    key: &str,
    planned: &[String],
    fields: &Fields,
    packages: &Path,
    named: &mut BTreeSet<String>,
) -> Result<(), String> {
    let Some(CValue::Obj(files)) = fields.get("files") else {
        return Err(format!("successful build for {key} requires files"));
    };
    if let Some(missing) = planned.iter().find(|name| !files.contains_key(*name)) {
        return Err(format!("successful build for {key} did not make {missing}"));
    }
    for name in files.keys() {
        if !is_valid_name(name) {
            return Err(format!("invalid file name of {key}"));
        }
        let path = packages.join(name);
        let meta = fs::symlink_metadata(&path).map_err(|e| format!("PKG-CHANGED {name}: {e}"))?;
        if !meta.is_file() || linked(&meta) {
            return Err(format!("PKG-CHANGED {name} is a link or no file"));
        }
        let (now, _) = hash_file(&path).map_err(|e| format!("PKG-CHANGED {name}: {e}"))?;
        if string(files, name)? != now.to_string() {
            return Err(format!("PKG-CHANGED {name} is not the file that was built"));
        }
        named.insert(name.clone());
    }
    Ok(())
}

/// What is in `packages` and not in `named`, sorted. The folder of the build results may be in there.
fn unnamed(packages: &Path, results: &Path, named: &BTreeSet<String>) -> Result<Vec<String>, String> {
    let results = fs::canonicalize(results).map_err(|e| e.to_string())?;
    let mut found = Vec::new();
    for (i, item) in fs::read_dir(packages).map_err(|e| e.to_string())?.enumerate() {
        if i >= MAX_FILES {
            return Err("too many files in the packages directory".into());
        }
        let item = item.map_err(|e| e.to_string())?;
        let name = item.file_name().to_string_lossy().into_owned();
        let meta = fs::symlink_metadata(item.path()).map_err(|e| e.to_string())?;
        let is_results =
            meta.is_dir() && !linked(&meta) && fs::canonicalize(item.path()).is_ok_and(|path| path == results);
        if !is_results && !named.contains(&name) {
            found.push(name);
        }
    }
    found.sort();
    Ok(found)
}

/// Which planned packages were built, and the files of those that were.
type Evidence = (BTreeMap<String, bool>, BTreeSet<String>);

fn evidence(dir: &Path, packages: &Path, plan: &mut Plan<'_>) -> Result<Evidence, String> {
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
        // A package in here would be seen by nobody.
        let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if !meta.is_file() || linked(&meta) || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json")) {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            return Err(format!("no build record among the results: {name}"));
        }
        paths.push(path);
    }
    paths.sort();
    let mut left = 64usize << 20;
    let mut results = BTreeMap::new();
    let mut named = BTreeSet::new();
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
        let expected = plan.expected.get(&key).ok_or_else(|| format!("unplanned build {key}"))?;
        if (fields.contains_key("version") && string(fields, "version")? != plan.version)
            || (fields.contains_key("file_name") && string(fields, "file_name")? != expected.file)
        {
            return Err(format!("wrong package or version for {key}"));
        }
        let success = string(fields, "status")? == "success";
        if success && !fields.contains_key("version") && !fields.contains_key("file_name") {
            return Err(format!("successful build for {key} requires version or file_name"));
        }
        if success {
            unchanged(&key, &expected.files, fields, packages, &mut named)?;
        }
        if results.insert(key, success).is_some() {
            return Err("duplicate build result".into());
        }
        plan.internal |= metadata_marker(fields)?;
    }
    Ok((results, named))
}

/// Remove the verdict of an earlier run below `out`.
fn withdraw(out: &Path) -> Result<(), String> {
    let packages = out.join("packages");
    for dir in [out, packages.as_path()] {
        if fs::symlink_metadata(dir).is_ok_and(|m| linked(&m)) {
            return Err("refusing linked output root".into());
        }
    }
    match fs::remove_file(packages.join("gate.json")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("gate.json: {e}")),
        _ => Ok(()),
    }
}

pub(super) fn run(args: &[String]) -> Result<bool, String> {
    // Before anything can be refused, the flags included: a refusal must leave no verdict to read.
    for pair in args.windows(2).filter(|pair| pair[0] == "--out" && !pair[1].starts_with("--")) {
        withdraw(Path::new(&pair[1]))?;
    }
    let opts = flags(
        args,
        &[
            "--plan",
            "--results",
            "--packages",
            "--branding",
            "--channel",
            "--out",
            "--matrix",
            "--apps",
            "--status",
            "--phase",
        ],
    )?;
    let packages = Path::new(required(&opts, "--out")?).join("packages");
    let doc = json(&read(Path::new(required(&opts, "--plan")?), MAX_PLAN)?)?;
    let mut plan = validate(&doc)?;
    // A plan that leaves out a platform or an app would pass without its build.
    if doc != super::generate(&opts)? {
        return Err("PLAN-MISMATCH the plan is not the one of the matrix, apps and phase".into());
    }
    if !plan.expected.values().any(|e| e.tier == Tier::Tier1) {
        return Err("cannot release a plan without a Tier 1 package".into());
    }
    let channel = Channel::parse(required(&opts, "--channel")?).ok_or("invalid release channel")?;
    plan.internal |= branding(Path::new(required(&opts, "--branding")?))?;
    let (results_dir, files_dir) =
        (Path::new(required(&opts, "--results")?), Path::new(required(&opts, "--packages")?));
    if linked(&fs::symlink_metadata(files_dir).map_err(|e| format!("--packages: {e}"))?) {
        return Err("refusing linked packages directory".into());
    }
    let (results, named) = evidence(results_dir, files_dir, &mut plan)?;
    // The file of a Tier 1 package without a successful build: that package is a reason already.
    let known: BTreeSet<&str> = plan
        .expected
        .iter()
        .filter(|(key, e)| e.tier == Tier::Tier1 && results.get(*key) != Some(&true))
        .flat_map(|(_, e)| e.files.iter().map(String::as_str))
        .collect();
    let strange: Vec<String> = unnamed(files_dir, results_dir, &named)?
        .into_iter()
        .filter(|name| !known.contains(name.as_str()))
        .map(|name| format!("unnamed file {name}"))
        .collect();
    let mut blocked = Vec::new();
    let mut notes = Vec::new();
    for (key, e) in &plan.expected {
        if results.get(key) != Some(&true) {
            if e.tier == Tier::Tier1 {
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
    blocked.extend(strange.iter().map(String::as_str));
    let pass = blocked.is_empty();
    let report = CValue::Obj(Fields::from([
        ("release".into(), text(plan.version)),
        ("verdict".into(), text(if pass { "pass" } else { "block" })),
        ("internal".into(), CValue::Bool(plan.internal)),
        ("blocked".into(), super::strings(&blocked)),
        ("notes".into(), super::strings(&notes)),
    ]));
    write(&packages, "gate.json", &report)?;
    Ok(pass)
}
