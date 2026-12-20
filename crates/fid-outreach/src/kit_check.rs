//! Offline demonstration kit preflight (OUTR.LAUNCH.KIT.CHECK).
//! Verify the complete inventory and human-review record before allowing an opt-in replay.
//! The CI container, not an environment variable, enforces network isolation.
#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use crate::ann_check::{relative, Report};
use crate::{cli_util::Args, content_replay, launch_gate, launch_plan, review_gate};
use fid_types::Digest;
use fid_vocab::RuleSet;
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::Duration;
use toml::Value;

const MANIFEST: &str = "kit.toml";
const MAX_ENTRIES: usize = 8192;
const MAX_KIT_BYTES: u64 = 32 * 1024 * 1024 * 1024;

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("ManifestParse: missing or invalid {key}"))
}

fn path<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    let name = text(value, key)?;
    if !relative(name) || name.eq_ignore_ascii_case(MANIFEST) {
        return Err(format!("ManifestParse: invalid path in {key}"));
    }
    Ok(name)
}

fn rows<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| format!("ManifestParse: expected array {key}"))
}

struct Kit<'a> {
    release: &'a str,
    files: BTreeMap<&'a str, Digest>,
    devices: &'a [Value],
    material: BTreeSet<&'a str>,
    review: &'a str,
    project: &'a str,
    journal: &'a str,
    fid: &'a str,
}

impl<'a> Kit<'a> {
    fn parse(t: &'a Value) -> Result<Self, String> {
        let release = text(t, "release")?;
        if t.get("version").and_then(Value::as_integer) != Some(1) || !launch_gate::is_release_tag(release) {
            return Err("ManifestParse: invalid version or release".into());
        }
        let mut files = BTreeMap::new();
        for row in rows(t, "file")? {
            let file = path(row, "path")?;
            let raw = text(row, "sha256")?;
            let hash = Digest::parse(&format!("sha256:{}", raw.strip_prefix("sha256:").unwrap_or(raw)))
                .map_err(|_| format!("ManifestParse: invalid SHA-256 for {file}"))?;
            if files.insert(file, hash).is_some() {
                return Err(format!("ManifestParse: duplicate path {file}"));
            }
        }
        let hardware = rows(t, "hardware")?;
        for h in hardware {
            text(h, "item")?;
            if !h.get("qty").and_then(Value::as_integer).is_some_and(|n| n > 0) {
                return Err("ManifestParse: hardware quantity must be a positive integer".into());
            }
        }
        // The scan kit uses devices = [] for the empty list. Populated lists use [[device]].
        let devices = match (t.get("device"), t.get("devices")) {
            (Some(_), None) => rows(t, "device")?,
            (None, Some(_)) => rows(t, "devices")?,
            _ => return Err("ManifestParse: supply exactly one device list".into()),
        };
        let mut material = BTreeSet::new();
        for m in rows(t, "material")? {
            let name = m.as_str().filter(|s| relative(s)).ok_or("ManifestParse: invalid material path")?;
            material.insert(name);
        }
        if files.is_empty() || hardware.is_empty() || material.is_empty() {
            return Err("ManifestParse: files, hardware and material must be nonempty".into());
        }
        let demo = t.get("demo").ok_or("ManifestParse: missing demo")?;
        Ok(Self {
            release,
            files,
            devices,
            material,
            review: path(t, "review_record")?,
            project: path(demo, "example_project")?,
            journal: path(demo, "journal")?,
            fid: path(demo, "fid")?,
        })
    }

    fn devices(&self, report: &mut Report) -> Result<(), String> {
        for (i, row) in self.devices.iter().enumerate() {
            let class = text(row, "class")?;
            let valid = match row.get("mode").and_then(Value::as_str) {
                Some("simulator") => {
                    row.get("simulator_file").and_then(Value::as_str).is_some_and(|name| self.files.contains_key(name))
                }
                Some("operator") => {
                    text(row, "operator_role").is_ok()
                        && row.get("approval_station").and_then(Value::as_bool) == Some(true)
                }
                _ => false,
            };
            if !valid {
                report.add(class, "device_rule", &format!("device[{i}]"), None)?;
            }
        }
        Ok(())
    }

    fn inventory(&self, root: &Path, actual: &BTreeSet<String>, out: &mut Report) -> Result<(), String> {
        let mut remaining = MAX_KIT_BYTES;
        for name in actual {
            if let Some(expected) = self.files.get(name.as_str()) {
                let file = fs::File::open(root.join(name)).map_err(unreadable)?;
                let mut hash = Sha256::new();
                let len = std::io::copy(&mut file.take(remaining + 1), &mut hash).map_err(unreadable)?;
                remaining = remaining.checked_sub(len).ok_or("KitUnreadable: kit larger than 32 GiB")?;
                let digest = Digest::from_bytes(hash.finalize().into());
                if &digest != expected {
                    out.add(name, "digest_mismatch", digest.as_ref(), None)?;
                }
            } else {
                out.add(name, "file_unlisted", MANIFEST, None)?;
            }
        }
        for name in self.files.keys().chain(&self.material).copied().chain([self.fid, self.journal, self.review]) {
            if !actual.contains(name) {
                out.add(name, "file_missing", MANIFEST, None)?;
            }
        }
        let prefix = format!("{}/", self.project);
        if !actual.contains(self.project) && !actual.iter().any(|name| name.starts_with(&prefix)) {
            out.add(self.project, "file_missing", MANIFEST, None)?;
        }
        Ok(())
    }

    fn review(&self, root: &Path, args: &Args, report: &mut Report) -> Result<(), String> {
        let gate = review_gate::run(&review_gate::Inputs {
            record: &root.join(self.review),
            release: self.release,
            authors: &[args.required("--author")?.into()],
            roster: Path::new(args.required("--roster")?),
            checklist: Path::new(args.required("--checklist")?),
            bots: None,
        })
        .map_err(|e| format!("{}: {e}", e.code()))?;
        for finding in gate.findings {
            report.add(self.review, finding.code.as_str(), &finding.item, None)?;
        }
        Ok(())
    }

    /// Copy only verified project entries. Never descend through the live tree a second time.
    fn replay(&self, root: &Path, out: &mut Report) -> Result<(), String> {
        let scratch = tempfile::tempdir().map_err(unreadable)?;
        let prefix = format!("{}/", self.project);
        let mut remaining = MAX_KIT_BYTES;
        for &name in self.files.keys().filter(|&&name| name == self.project || name.starts_with(&prefix)) {
            let dest = scratch.path().join(name);
            fs::create_dir_all(dest.parent().ok_or("KitUnreadable: invalid project")?).map_err(unreadable)?;
            let file = fs::File::open(root.join(name)).map_err(unreadable)?;
            let mut copy = fs::File::create_new(dest).map_err(unreadable)?;
            let len = std::io::copy(&mut file.take(remaining + 1), &mut copy).map_err(unreadable)?;
            remaining = remaining.checked_sub(len).ok_or("KitUnreadable: project too large")?;
        }
        let result = content_replay::run(
            &root.join(self.fid),
            &scratch.path().join(self.project),
            &root.join(self.journal),
            Duration::from_secs(600),
        );
        match result {
            Ok(s) if s == "IDENTICAL" => Ok(()),
            Ok(reason) | Err(reason) => out.add(self.journal, "demo_not_identical", &reason, None),
        }
    }
}

fn unreadable(error: std::io::Error) -> String {
    format!("KitUnreadable: {error}")
}

/// Include dot files. Reject links, pipes, device files and other non-regular entries.
fn inventory(root: &Path) -> Result<BTreeSet<String>, String> {
    let mut todo = vec![(root.to_owned(), 0)];
    let mut remaining = MAX_ENTRIES;
    let mut files = BTreeSet::new();
    while let Some((dir, depth)) = todo.pop() {
        if depth > 32 {
            return Err("KitUnreadable: folder depth exceeds 32".into());
        }
        for item in fs::read_dir(dir).map_err(unreadable)? {
            remaining = remaining.checked_sub(1).ok_or("KitUnreadable: too many entries")?;
            let entry = item.map_err(unreadable)?;
            let kind = entry.file_type().map_err(unreadable)?;
            let path = entry.path();
            let name = path.strip_prefix(root).ok().and_then(Path::to_str).ok_or("KitUnreadable: invalid file name")?;
            let name = name.replace(std::path::MAIN_SEPARATOR, "/");
            if !relative(&name) {
                return Err(format!("KitUnreadable: invalid path {name}"));
            }
            if kind.is_dir() {
                todo.push((path, depth + 1));
            } else if !kind.is_file() {
                return Err(format!("KitUnreadable: non-regular entry {name}"));
            } else if name != MANIFEST {
                files.insert(name);
            }
        }
    }
    Ok(files)
}

pub(crate) fn check(args: &Args, rules: &RuleSet) -> Result<Report, String> {
    let root = Path::new(args.required("--kit")?).canonicalize().map_err(unreadable)?;
    let actual = inventory(&root)?;
    let source = launch_plan::read_text(&root.join(MANIFEST)).map_err(|e| format!("KitUnreadable: {e}"))?;
    let value = source.parse::<Value>().map_err(|e| format!("ManifestParse: {}", e.message()))?;
    let kit = Kit::parse(&value)?;
    let mut report = Report::default();
    kit.inventory(&root, &actual, &mut report)?;
    kit.devices(&mut report)?;
    for &name in &kit.material {
        let ext = Path::new(name).extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
        if actual.contains(name) && fid_vocab::claims::EXTENSIONS.contains(&ext.as_str()) {
            let source = fid_vocab::claims::read_input(&root.join(name)).map_err(|e| format!("KitUnreadable: {e}"))?;
            report.lint(name, &source, rules)?;
        }
    }
    if actual.contains(kit.review) {
        kit.review(&root, args, &mut report)?;
    }
    if args.flag("--run") && report.ok() {
        kit.replay(&root, &mut report)?;
    }
    Ok(report)
}
