//! Advisories in the OSV format, and whether one of them is about a version of a package.
//!
//! The evaluation follows the pseudocode of the OSV schema. Where a file cannot be evaluated, the
//! version counts as affected and the finding says so: a person decides then, and not a guess.

use super::cvss::base_score;
use super::Severity;
use crate::qual::vex::is_vuln_id;
use fid_canon::{parse_with_limits, CValue};
use std::cmp::Ordering;
use std::collections::BTreeMap;

const MAX_DEPTH: usize = 32;

type Object = BTreeMap<String, CValue>;

/// The parts of an advisory that the scan needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advisory {
    pub id: String,
    pub aliases: Vec<String>,
    pub severity: Severity,
    /// The highest CVSS 3 base score, in tenths.
    pub score: Option<u32>,
    pub affected: Vec<Affected>,
}

/// One `affected` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Affected {
    pub ecosystem: String,
    pub name: String,
    versions: Vec<String>,
    ranges: Vec<Range>,
    /// In place of the advisory's own severity.
    severity: Option<(Severity, Option<u32>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Range {
    /// Sorted by version.
    Events(Vec<(Version, Event)>),
    /// Not one that can be evaluated.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Event {
    // In this order when they have the same version: `fixed` and `introduced` at one version give
    // affected, the careful reading.
    Fixed,
    Introduced,
    LastAffected,
    Limit,
}

/// Whether a version is affected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Hit {
    No,
    /// A range or the version could not be read.
    Unclear,
    Yes,
}

impl Advisory {
    /// Reads one file. `None` for an advisory that was withdrawn.
    pub fn parse(bytes: &[u8]) -> Result<Option<Advisory>, String> {
        let doc = parse_with_limits(bytes, crate::qual::input::MAX_INPUT_BYTES, MAX_DEPTH)
            .map_err(|e| format!("cannot be read as JSON: {e}"))?;
        let CValue::Obj(doc) = doc else { return Err("is no object".into()) };
        let id = string(&doc, "id").filter(|id| is_vuln_id(id)).ok_or("has no id of the right form")?;
        if doc.contains_key("withdrawn") {
            return Ok(None);
        }
        let aliases = strings(&doc, "aliases").ok_or("aliases is no list of texts")?;
        if !aliases.iter().all(|a| is_vuln_id(a)) {
            return Err("has an alias of the wrong form".into());
        }
        let label = label(&doc);
        let mut affected = Vec::new();
        for entry in objects(&doc, "affected").ok_or("affected is no list of objects")? {
            // An entry without a package is about a git repository alone (`GIT` ranges): no
            // component of an SBOM can be it.
            if !entry.contains_key("package") {
                continue;
            }
            affected.push(Affected::parse(entry, label).ok_or("has an affected entry of the wrong form")?);
        }
        let (severity, score) = severity(&doc, label).ok_or("severity is no list of objects")?;
        Ok(Some(Advisory { id: id.to_string(), aliases, severity, score, affected }))
    }

    /// Whether the version of the package is affected, with the severity.
    pub fn hit(&self, ecosystem: &str, name: &str, version: &str) -> (Hit, Severity, Option<u32>) {
        let entries = self.affected.iter().filter(|a| a.is_about(ecosystem, name));
        let mut out = (Hit::No, self.severity, self.score);
        for entry in entries {
            let hit = entry.hit(version);
            let (severity, score) = entry.severity.unwrap_or((self.severity, self.score));
            if hit > Hit::No && (out.0 == Hit::No || (severity, score) > (out.1, out.2)) {
                (out.1, out.2) = (severity, score);
            }
            out.0 = out.0.max(hit);
        }
        out
    }
}

impl Affected {
    fn parse(entry: &Object, label: Option<Severity>) -> Option<Affected> {
        let Some(CValue::Obj(package)) = entry.get("package") else { return None };
        let ecosystem = string(package, "ecosystem")?;
        let mut ranges = Vec::new();
        for range in objects(entry, "ranges")? {
            ranges.push(events(range, ecosystem).map_or(Range::Unknown, Range::Events));
        }
        let own = entry.contains_key("severity").then(|| severity(entry, label)).flatten();
        Some(Affected {
            ecosystem: ecosystem.to_string(),
            name: string(package, "name")?.to_string(),
            versions: strings(entry, "versions")?,
            ranges,
            severity: own,
        })
    }

    pub fn is_about(&self, ecosystem: &str, name: &str) -> bool {
        self.ecosystem == ecosystem && (self.name == "*" || plain(&self.name) == plain(name))
    }

    fn hit(&self, version: &str) -> Hit {
        if self.versions.iter().any(|v| v == version) {
            return Hit::Yes;
        }
        if self.ranges.is_empty() {
            // Without versions either the entry names the package and no version at all. The OSV
            // pseudocode calls that not affected; here it is unclear, and so counts as affected.
            return if self.versions.is_empty() { Hit::Unclear } else { Hit::No };
        }
        let version = Version::parse(version);
        let hits = self.ranges.iter().map(|range| match (range, &version) {
            (Range::Events(events), Some(v)) if inside(events, v) => Hit::Yes,
            (Range::Events(_), Some(_)) => Hit::No,
            _ => Hit::Unclear,
        });
        hits.max().unwrap_or(Hit::No)
    }
}

/// A name for comparisons: crates.io takes `-` and `_` and both cases for the same name.
pub fn plain(name: &str) -> String {
    name.to_ascii_lowercase().replace('_', "-")
}

/// `IncludedInRanges` of the OSV schema, for one range.
fn inside(events: &[(Version, Event)], v: &Version) -> bool {
    let mut limits = events.iter().filter(|e| e.1 == Event::Limit).peekable();
    if limits.peek().is_some() && !limits.any(|(limit, _)| v < limit) {
        return false;
    }
    let mut vulnerable = false;
    for (at, event) in events {
        match event {
            Event::Introduced if v >= at => vulnerable = true,
            Event::Fixed if v >= at => vulnerable = false,
            Event::LastAffected if v > at => vulnerable = false,
            _ => {}
        }
    }
    vulnerable
}

/// The events of a range of type `SEMVER`, or of type `ECOSYSTEM` for crates.io, whose versions are
/// SemVer; sorted. `None` for another type or a wrong event.
fn events(range: &Object, ecosystem: &str) -> Option<Vec<(Version, Event)>> {
    match string(range, "type") {
        Some("SEMVER") => {}
        Some("ECOSYSTEM") if ecosystem == "crates.io" => {}
        _ => return None,
    }
    let mut out = Vec::new();
    for event in objects(range, "events")? {
        let mut fields = event.iter();
        let (Some((name, CValue::Str(version))), None) = (fields.next(), fields.next()) else { return None };
        let event = match name.as_str() {
            "introduced" => Event::Introduced,
            "fixed" => Event::Fixed,
            "last_affected" => Event::LastAffected,
            // No limit at all.
            "limit" if version == "*" => continue,
            "limit" => Event::Limit,
            _ => return None,
        };
        let version = if version == "0" { Version::first() } else { Version::parse(version)? };
        out.push((version, event));
    }
    out.sort();
    out.iter().any(|e| e.1 == Event::Introduced).then_some(out)
}

/// The worst of the CVSS scores and the label of the database.
fn severity(of: &Object, label: Option<Severity>) -> Option<(Severity, Option<u32>)> {
    let entries = objects(of, "severity")?;
    let scores: Vec<Option<u32>> = entries.iter().map(|e| string(e, "score").and_then(base_score)).collect();
    let best = scores.iter().flatten().max().copied();
    let band = match (best, label) {
        (Some(score), label) => Severity::of_score(score).max(label.unwrap_or(Severity::None)),
        (None, Some(label)) => label,
        // A score that cannot be read could be anything.
        (None, None) if !scores.is_empty() => Severity::Critical,
        (None, None) => Severity::Unknown,
    };
    Some((band, best))
}

/// `database_specific.severity`, as the GitHub advisories have it.
fn label(doc: &Object) -> Option<Severity> {
    let Some(CValue::Obj(own)) = doc.get("database_specific") else { return None };
    match string(own, "severity")?.to_ascii_uppercase().as_str() {
        "CRITICAL" => Some(Severity::Critical),
        "HIGH" => Some(Severity::High),
        "MODERATE" | "MEDIUM" => Some(Severity::Medium),
        "LOW" => Some(Severity::Low),
        _ => None,
    }
}

fn string<'a>(of: &'a Object, name: &str) -> Option<&'a str> {
    match of.get(name) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// A list that need not be there.
fn strings(of: &Object, name: &str) -> Option<Vec<String>> {
    match of.get(name) {
        None => Some(Vec::new()),
        Some(CValue::Arr(list)) => list
            .iter()
            .map(|v| match v {
                CValue::Str(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        Some(_) => None,
    }
}

fn objects<'a>(of: &'a Object, name: &str) -> Option<Vec<&'a Object>> {
    match of.get(name) {
        None => Some(Vec::new()),
        Some(CValue::Arr(list)) => list
            .iter()
            .map(|v| match v {
                CValue::Obj(o) => Some(o),
                _ => None,
            })
            .collect(),
        Some(_) => None,
    }
}

/// A version of Semantic Versioning 2.0.0, without its build metadata, which does not count in
/// comparisons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    numbers: [u64; 3],
    /// Empty for a release.
    pre: Vec<Identifier>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Identifier {
    // Numbers sort before texts.
    Number(u64),
    Text(String),
}

impl Version {
    /// `0.0.0-0`, the first version of all: `0` in an `introduced` event.
    fn first() -> Version {
        Version { numbers: [0; 3], pre: vec![Identifier::Number(0)] }
    }

    pub fn parse(s: &str) -> Option<Version> {
        let (s, build) = s.split_once('+').map_or((s, None), |(v, b)| (v, Some(b)));
        let (core, pre) = s.split_once('-').map_or((s, None), |(v, p)| (v, Some(p)));
        let plain = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if build.is_some_and(|b| !b.split('.').all(plain)) {
            return None;
        }
        let number = |t: &str| {
            let digits = !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
            (digits && (t == "0" || !t.starts_with('0'))).then(|| t.parse::<u64>().ok()).flatten()
        };
        let mut parts = core.split('.');
        let mut next = || parts.next().and_then(number);
        let numbers = [next()?, next()?, next()?];
        if parts.next().is_some() {
            return None;
        }
        let identifier = |t: &str| match t.bytes().all(|b| b.is_ascii_digit()) {
            true => number(t).map(Identifier::Number),
            false => plain(t).then(|| Identifier::Text(t.to_string())),
        };
        let pre = pre.map_or(Some(Vec::new()), |p| p.split('.').map(identifier).collect())?;
        Some(Version { numbers, pre })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Version) -> Ordering {
        // A release comes after its pre-releases; those compare part by part.
        self.numbers
            .cmp(&other.numbers)
            .then_with(|| self.pre.is_empty().cmp(&other.pre.is_empty()))
            .then_with(|| self.pre.cmp(&other.pre))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Version) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
