//! Release channels (spec node `ECO.REL.PROC.CHANNEL`): when a beta may become stable
//! (`rel promote-check`), the list of what a release published (`rel manifest`,
//! `release-manifest.json`, `schemas/release-manifest.v1.json`) and the feed an installed program may
//! read (`rel feed`, `<channel>.json`, `schemas/channel-feed.v1.json`, the payload of the DSSE
//! envelope that `ECO.REL.SIGN.CUSTODY` signs, payload type [`FEED_PAYLOAD_TYPE`]).
//!
//! Inputs, all JSON unless noted:
//!
//! - tag history (`--history`): `[{tag, commit, channel, published_at}]`; `published_at` of a tag
//!   that is not published yet is the time of the tag;
//! - issue export (`--issues`): `[{number, state, labels: [text], milestone: "1.4.0" | null}]`. An
//!   open `release-blocker` blocks every release unless its milestone is exactly another version;
//! - package plan (`--plan`): `version` and `artefacts[] {file_name, kind, os, arch, tier}`. A `.deb`,
//!   `.rpm` or `.zip` beside a planned `.tar.gz` or `.msi` is a variant of it, and just as required;
//! - release facts (`--release`): `{version, channel, commit, date, apps: [{id, status}], notes_url,
//!   download_url, advisories: [id]}`, `date` in UTC as `YYYY-MM-DDThh:mm:ssZ`;
//! - `release/venues.toml` and, for the lts feed, `release/lts.toml` (`ECO.REL.LTS`).
//!
//! No clock is read and nothing is signed or sent. The same inputs give the same bytes (RFC 8785).

use crate::qual::input;
use crate::rel::sbom::is_valid_time;
use crate::rel::sums::{hash_file, is_valid_name};
use crate::rel::version::{parse_any, parse_tag, parse_version, Channel, Pre, Version};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// DSSE payload type of a channel feed (working name, D-002).
pub const FEED_PAYLOAD_TYPE: &str = "application/vnd.fid.channel-feed+json";
/// Days a beta must have been out before its commit becomes stable.
pub const SOAK_DAYS: u32 = 7;
/// Name of the release manifest.
pub const MANIFEST_FILE: &str = "release-manifest.json";
/// Label of an issue that stops a release.
pub const BLOCKER_LABEL: &str = "release-blocker";

pub const USAGE: &str = "usage: cargo xtask rel promote-check --tag vX.Y.Z --history <json> --issues <json>
       cargo xtask rel manifest --artefacts <dir> --plan <package-plan.json> --release <json> \
                         --venues <release/venues.toml> --out <dir> [--key-class release|nightly]
       cargo xtask rel feed --channel nightly|beta|stable|lts --manifest <release-manifest.json> \
                         (--previous <feed.json> | --first) --published-at <YYYY-MM-DDThh:mm:ssZ> [--lts-lines <release/lts.toml> [--line-ends <X.Y,..>]] [--sequence <n>] --out <dir>";

type Obj = BTreeMap<String, CValue>;

/// Why a command did not succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// The check failed, or the output must not be written: one line per finding, each beginning
    /// with its code. Exit 1.
    Refused(Vec<String>),
    /// An input is missing or malformed (`INPUT-PARSE`). Exit 2.
    Input(String),
}

fn refused<T>(line: String) -> Result<T, Fail> {
    Err(Fail::Refused(vec![line]))
}

fn bad(what: impl Into<String>) -> Fail {
    Fail::Input(what.into())
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn object(fields: Vec<(&str, CValue)>) -> CValue {
    CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn json(path: &Path) -> Result<CValue, Fail> {
    let bytes = input::read(path).map_err(bad)?;
    parse_with_limits(&bytes, input::MAX_INPUT_BYTES, 32).map_err(|e| bad(format!("{}: {e}", path.display())))
}

fn as_obj<'a>(v: &'a CValue, at: &str) -> Result<&'a Obj, Fail> {
    match v {
        CValue::Obj(o) => Ok(o),
        _ => Err(bad(format!("{at} must be an object"))),
    }
}

fn list<'a>(v: Option<&'a CValue>, at: &str) -> Result<&'a [CValue], Fail> {
    match v {
        Some(CValue::Arr(a)) => Ok(a),
        _ => Err(bad(format!("{at} must be a list"))),
    }
}

/// A text of one line.
fn string(o: &Obj, key: &str, at: &str) -> Result<String, Fail> {
    match o.get(key) {
        Some(CValue::Str(s)) if !s.is_empty() && s.len() <= 2048 && !s.chars().any(char::is_control) => Ok(s.clone()),
        _ => Err(bad(format!("{at}: `{key}` must be a text"))),
    }
}

fn strings(o: &Obj, key: &str, at: &str) -> Result<Vec<String>, Fail> {
    let items = list(o.get(key), &format!("{at}: `{key}`"))?;
    let text = |v: &CValue| match v {
        CValue::Str(s) if !s.is_empty() && !s.chars().any(char::is_control) => Ok(s.clone()),
        _ => Err(bad(format!("{at}: `{key}` must hold texts"))),
    };
    items.iter().map(text).collect()
}

fn time(o: &Obj, key: &str, at: &str) -> Result<String, Fail> {
    let t = string(o, key, at)?;
    if is_valid_time(&t) {
        Ok(t)
    } else {
        Err(bad(format!("{at}: `{key}` must be YYYY-MM-DDThh:mm:ssZ")))
    }
}

fn https(o: &Obj, key: &str, at: &str) -> Result<String, Fail> {
    let u = string(o, key, at)?;
    let ok =
        u.strip_prefix("https://").is_some_and(|r| !r.is_empty() && !u.contains([' ', '"', '<', '>', '\\', '#', '?']));
    if ok {
        Ok(u)
    } else {
        Err(bad(format!("{at}: `{key}` must be a plain https URL")))
    }
}

fn seconds(t: &str) -> Result<i64, Fail> {
    crate::rel::pkg::epoch(t).map(i64::from).map_err(bad)
}

// ------------------------------------------------------------------ promotion

/// REQ-001: whether stable tag `tag` may be released, from the tag history and issue export.
pub fn promote_check(tag: &str, history: &CValue, issues: &CValue) -> Result<(), Fail> {
    let version = parse_tag(tag).map_err(|e| bad(e.to_string()))?;
    if version.pre.is_some() {
        return Err(bad(format!("{tag} is not a stable tag")));
    }
    let mut own = None;
    let mut betas = Vec::new();
    for (i, row) in list(Some(history), "history")?.iter().enumerate() {
        let at = format!("history[{i}]");
        let o = as_obj(row, &at)?;
        let (name, commit) = (string(o, "tag", &at)?, string(o, "commit", &at)?);
        let (channel, at_time) = (string(o, "channel", &at)?, seconds(&time(o, "published_at", &at)?)?);
        if name == tag {
            if own.replace((commit, at_time)).is_some() {
                return Err(bad(format!("history lists {tag} twice")));
            }
        } else if channel == Channel::Beta.name() {
            let beta = parse_tag(&name).map_err(|e| bad(format!("{at}: {e}")))?;
            // The channel is what the history says; the tag has to agree.
            if !matches!(beta.pre, Some(Pre::Beta(_))) {
                return Err(bad(format!("{at}: {name} is in channel beta and is no beta tag")));
            }
            if (beta.major, beta.minor, beta.patch) == (version.major, version.minor, version.patch) {
                betas.push((commit, at_time));
            }
        }
    }
    let (commit, tagged) = own.ok_or_else(|| bad(format!("history does not list {tag}")))?;
    let mut findings = Vec::new();
    let first = betas.iter().filter(|(c, _)| *c == commit).map(|(_, t)| *t).min();
    match first {
        Some(published) => {
            let days = (tagged - published).div_euclid(86_400);
            if days < i64::from(SOAK_DAYS) {
                findings.push(format!("PROMOTE-SOAK {days}<{SOAK_DAYS}"));
            }
        }
        None if betas.is_empty() => findings.push(format!("PROMOTE-NO-BETA {version}")),
        None => findings.push(format!("PROMOTE-COMMIT {commit}")),
    }
    for (i, row) in list(Some(issues), "issues")?.iter().enumerate() {
        let at = format!("issues[{i}]");
        let o = as_obj(row, &at)?;
        let number = match o.get("number") {
            Some(CValue::Num(n)) if n.fract() == 0.0 && *n > 0.0 && *n < 1e9 => *n as u32,
            _ => return Err(bad(format!("{at}: `number` must be an issue number"))),
        };
        let open = match string(o, "state", &at)?.as_str() {
            "open" => true,
            "closed" => false,
            _ => return Err(bad(format!("{at}: `state` must be open or closed"))),
        };
        let concerns = match o.get("milestone") {
            None | Some(CValue::Null) => true,
            // A milestone that is no version ("1.4", "1.4.0 GA") may mean this one: only an exact
            // other version lets the release pass.
            Some(_) => {
                let milestone = string(o, "milestone", &at)?;
                parse_version(milestone.strip_prefix('v').unwrap_or(&milestone)).map_or(true, |m| m == version)
            }
        };
        if open && concerns && strings(o, "labels", &at)?.iter().any(|l| l == BLOCKER_LABEL) {
            findings.push(format!("PROMOTE-BLOCKER #{number}"));
        }
    }
    if findings.is_empty() {
        Ok(())
    } else {
        Err(Fail::Refused(findings))
    }
}

// ------------------------------------------------------------------ manifest

/// One place where releases are published.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Venue {
    id: String,
    kind: String,
    url_prefix: String,
    channels: Vec<Channel>,
}

fn venues(path: &Path) -> Result<Vec<Venue>, Fail> {
    let at = path.display();
    let bytes = input::read(path).map_err(bad)?;
    let shared = crate::rel::gates::parse_venues(&bytes).map_err(|e| bad(e.to_string()))?;
    let table: toml::Table = String::from_utf8_lossy(&bytes).parse().map_err(|e| bad(format!("{at}: {e}")))?;
    let rows = table.get("venue").and_then(toml::Value::as_array).map_or(&[][..], Vec::as_slice);
    let mut out = Vec::new();
    for (v, row) in shared.into_iter().zip(rows) {
        let field = |k: &str| input::text(row.get(k), 512).map_err(|e| bad(format!("{at}: {}: {k} {e}", v.id)));
        let (kind, url_prefix) = (field("kind")?, field("url_prefix")?);
        if !["release_host", "mirror", "store"].contains(&kind.as_str()) {
            return Err(bad(format!("{at}: {}: kind must be release_host, mirror or store", v.id)));
        }
        if !url_prefix.starts_with("https://") || !url_prefix.ends_with('/') {
            return Err(bad(format!("{at}: {}: url_prefix must begin with https:// and end with /", v.id)));
        }
        out.push(Venue { id: v.id, kind, url_prefix, channels: v.channels });
    }
    Ok(out)
}

/// What the plan says about a file.
struct Planned {
    os: String,
    arch: String,
    tier: String,
}

/// The names of a planned package and of the variants the package builders write beside it. The same in
/// `rel pkg-gate`, so that no variant is missed there and asked for here.
pub(super) fn with_variants(os: &str, kind: &str, name: &str) -> Vec<String> {
    let variants: &[(&str, &str)] = match (os, kind) {
        ("macos", _) | ("windows", "app") => &[],
        ("windows", _) => &[(".msi", ".zip")],
        _ => &[(".tar.gz", ".deb"), (".tar.gz", ".rpm")],
    };
    let beside = variants.iter().filter_map(|(from, to)| name.strip_suffix(from).map(|stem| format!("{stem}{to}")));
    std::iter::once(name.to_string()).chain(beside).collect()
}

/// The planned files and the variants the package builders write beside them.
fn planned(plan: &CValue, version: &str) -> Result<BTreeMap<String, Planned>, Fail> {
    let top = as_obj(plan, "plan")?;
    if string(top, "version", "plan")? != version {
        return Err(bad(format!("the plan is not one of release {version}")));
    }
    let mut out = BTreeMap::new();
    for (i, row) in list(top.get("artefacts"), "plan: `artefacts`")?.iter().enumerate() {
        let at = format!("plan: artefacts[{i}]");
        let o = as_obj(row, &at)?;
        let name = string(o, "file_name", &at)?;
        let (os, kind) = (string(o, "os", &at)?, string(o, "kind", &at)?);
        for n in with_variants(&os, &kind, &name) {
            let facts =
                Planned { os: string(o, "os", &at)?, arch: string(o, "arch", &at)?, tier: string(o, "tier", &at)? };
            out.insert(n, facts);
        }
    }
    Ok(out)
}

/// The kind of a file no package plan names, from its name.
fn kind_by_name(name: &str) -> Option<&'static str> {
    match name {
        crate::rel::sums::SUMS_FILE | crate::rel::sums::STATEMENT_FILE => Some("checksums"),
        n if n.ends_with(".sig") || n.ends_with(".dsse.json") => Some("signature"),
        n if n.ends_with(".spdx.json") => Some("sbom"),
        n if n.ends_with("+src.tar.gz") => Some("source"),
        n if n.ends_with("-web.zip") || n.ends_with("-web.tar.gz") => Some("web"),
        _ => None,
    }
}

/// Inputs of [`manifest`].
#[derive(Debug, Clone)]
pub struct ManifestInputs<'a> {
    pub artefacts: &'a Path,
    pub plan: &'a Path,
    pub release: &'a Path,
    pub venues: &'a Path,
    /// `--key-class`; by default the channel's own.
    pub key_class: Option<&'a str>,
}

/// REQ-002 and REQ-007: the release manifest of the files in a folder.
pub fn manifest(i: &ManifestInputs<'_>) -> Result<Vec<u8>, Fail> {
    let release = json(i.release)?;
    let at = "release";
    let o = as_obj(&release, at)?;
    let version = string(o, "version", at)?;
    let parsed = parse_version(&version).map_err(|e| bad(e.to_string()))?;
    let name = string(o, "channel", at)?;
    let channel = Channel::parse(&name).ok_or_else(|| bad(format!("unknown channel {name:?}")))?;
    if !channel.allows(&parsed) {
        return Err(bad(format!("version {version} does not belong to channel {name}")));
    }
    let own_class = if channel == Channel::Nightly { "nightly" } else { "release" };
    match i.key_class.unwrap_or(own_class) {
        c if c == own_class => {}
        "nightly" => return refused(format!("MANIFEST-NIGHTLY-KEY {name}")),
        "release" => return refused(format!("MANIFEST-RELEASE-KEY {name}")),
        other => return Err(bad(format!("unknown key class {other:?}"))),
    }
    let commit = string(o, "commit", at)?;
    if !matches!(commit.len(), 40 | 64) || !commit.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(bad("release: `commit` must be a full commit ID"));
    }
    let mut apps = BTreeMap::new();
    for (n, app) in list(o.get("apps"), "release: `apps`")?.iter().enumerate() {
        let at = format!("release: apps[{n}]");
        let app = as_obj(app, &at)?;
        let (id, status) = (string(app, "id", &at)?, string(app, "status", &at)?);
        if !["alpha", "beta", "ga"].contains(&status.as_str()) {
            return Err(bad(format!("{at}: `status` must be alpha, beta or ga")));
        }
        let row = object(vec![("id", text(&id)), ("status", text(&status))]);
        if apps.insert(id, row).is_some() {
            return Err(bad(format!("{at}: listed twice")));
        }
    }
    let mut advisories = strings(o, "advisories", at)?;
    advisories.sort();
    advisories.dedup();

    let venues: Vec<Venue> = venues(i.venues)?.into_iter().filter(|v| v.channels.contains(&channel)).collect();
    // Links point at the project's own release host; the other venues hold the same names.
    let host = venues.iter().find(|v| v.kind == "release_host").or(venues.first());
    let host = host.ok_or_else(|| bad(format!("no venue takes channel {name}")))?;
    let planned = planned(&json(i.plan)?, &version)?;

    let io = |e: std::io::Error| bad(format!("{}: {e}", i.artefacts.display()));
    let mut names = BTreeSet::new();
    for entry in std::fs::read_dir(i.artefacts).map_err(io)? {
        let entry = entry.map_err(io)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // Regular files only: what a link points at is not what a venue would serve.
        if !entry.file_type().map_err(io)?.is_file() || !is_valid_name(&name) {
            return Err(bad(format!("{name:?} in the artefact folder is not a file with a plain name")));
        }
        if name != MANIFEST_FILE {
            names.insert(name);
        }
    }
    let mut files = Vec::new();
    let mut findings: Vec<String> =
        planned.keys().filter(|n| !names.contains(*n)).map(|n| format!("MANIFEST-MISSING {n}")).collect();
    for name in &names {
        let (kind, facts) = match (planned.get(name), kind_by_name(name)) {
            (Some(p), _) => ("package", Some(p)),
            (None, Some(kind)) => (kind, None),
            (None, None) => {
                findings.push(format!("MANIFEST-UNPLANNED {name}"));
                continue;
            }
        };
        let (digest, size) = hash_file(&i.artefacts.join(name)).map_err(|e| bad(e.to_string()))?;
        let fact = |f: fn(&Planned) -> &str| facts.map_or(CValue::Null, |p| text(f(p)));
        files.push(object(vec![
            ("arch", fact(|p| &p.arch)),
            ("kind", text(kind)),
            ("name", text(name)),
            ("os", fact(|p| &p.os)),
            ("sha256", text(digest.hex())),
            ("signing_key", text(own_class)),
            ("size", CValue::Num(size as f64)),
            ("tier", fact(|p| &p.tier)),
            ("url", text(&format!("{}v{version}/{name}", host.url_prefix))),
        ]));
    }
    if !findings.is_empty() {
        return Err(Fail::Refused(findings));
    }
    if files.is_empty() {
        return Err(bad("the artefact folder is empty"));
    }
    let venue =
        |v: &Venue| object(vec![("id", text(&v.id)), ("kind", text(&v.kind)), ("url_prefix", text(&v.url_prefix))]);
    bytes(&object(vec![
        ("advisories", CValue::Arr(advisories.iter().map(|a| text(a)).collect())),
        ("apps", CValue::Arr(apps.into_values().collect())),
        ("artefacts", CValue::Arr(files)),
        ("channel", text(&name)),
        ("commit", text(&commit)),
        ("date", text(&time(o, "date", at)?)),
        ("download_url", text(&https(o, "download_url", at)?)),
        ("notes_url", text(&https(o, "notes_url", at)?)),
        ("schema_version", CValue::Num(1.0)),
        ("venues", CValue::Arr(venues.iter().map(venue).collect())),
        ("version", text(&version)),
    ]))
}

fn bytes(v: &CValue) -> Result<Vec<u8>, Fail> {
    to_canonical_bytes(v).map_err(|e| bad(e.to_string()))
}

// ------------------------------------------------------------------ feed

/// Inputs of [`feed`].
#[derive(Debug, Clone)]
pub struct FeedInputs<'a> {
    pub channel: Channel,
    pub manifest: &'a Path,
    /// The published feed this one replaces; `None` only for the channel's first.
    pub previous: Option<&'a Path>,
    /// `release/lts.toml`, for the lts channel.
    pub lts_lines: Option<&'a Path>,
    /// `--line-ends`: supported lts lines that this feed leaves out on purpose.
    pub line_ends: BTreeSet<String>,
    /// When this feed is published. Not the date of the release: a feed is renewed before it
    /// expires, also without a new release.
    pub published_at: &'a str,
    /// `--sequence`; by default one more than the previous.
    pub sequence: Option<u32>,
}

/// The release a feed announces: the manifest's facts and its installable files.
fn latest(manifest: &Obj, own_key: &str) -> Result<CValue, Fail> {
    let at = "manifest";
    let mut files = Vec::new();
    for (i, row) in list(manifest.get("artefacts"), "manifest: `artefacts`")?.iter().enumerate() {
        let at = format!("manifest: artefacts[{i}]");
        let o = as_obj(row, &at)?;
        if ["package", "web"].contains(&string(o, "kind", &at)?.as_str()) {
            if string(o, "signing_key", &at)? != own_key {
                return refused(format!("FEED-KEY {}", string(o, "name", &at)?));
            }
            let keep = ["arch", "name", "os", "sha256", "size", "url"];
            let field = |k: &&str| {
                o.get(*k).map(|v| ((*k).to_string(), v.clone())).ok_or_else(|| bad(format!("{at}: no `{k}`")))
            };
            files.push(CValue::Obj(keep.iter().map(field).collect::<Result<_, _>>()?));
        }
    }
    Ok(object(vec![
        ("advisories", CValue::Arr(strings(manifest, "advisories", at)?.iter().map(|a| text(a)).collect())),
        ("artefacts", CValue::Arr(files)),
        ("date", text(&time(manifest, "date", at)?)),
        ("download_url", text(&https(manifest, "download_url", at)?)),
        ("notes_url", text(&https(manifest, "notes_url", at)?)),
        ("version", text(&string(manifest, "version", at)?)),
    ]))
}

fn version_of(release: &CValue, at: &str) -> Result<Version, Fail> {
    parse_any(&string(as_obj(release, at)?, "version", at)?).map_err(|e| bad(format!("{at}: {e}")))
}

/// The lines of `release/lts.toml` that are supported on `date`, as `(major, minor)`.
fn supported_lines(path: &Path, date: &str) -> Result<BTreeSet<(u64, u64)>, Fail> {
    let at = path.display();
    let table: toml::Table =
        String::from_utf8_lossy(&input::read(path).map_err(bad)?).parse().map_err(|e| bad(format!("{at}: {e}")))?;
    let rows = table.get("line").and_then(toml::Value::as_array).ok_or_else(|| bad(format!("{at}: no [[line]]")))?;
    let mut out = BTreeSet::new();
    for row in rows {
        let field = |k: &str| input::text(row.get(k), 64).map_err(|e| bad(format!("{at}: {k} {e}")));
        let line = field("line")?;
        let id = line.split_once('.').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
        let id = id.ok_or_else(|| bad(format!("{at}: line {line:?} is not MAJOR.MINOR")))?;
        let end = field("end")?;
        if !is_valid_time(&format!("{end}T00:00:00Z")) {
            return Err(bad(format!("{at}: line {line}: end is no date")));
        }
        match field("status")?.as_str() {
            // The line is supported up to and including its last day.
            "supported" if date.get(..10).is_some_and(|d| d <= end.as_str()) => {
                out.insert(id);
            }
            "supported" | "ended" => {}
            other => return Err(bad(format!("{at}: line {line}: status {other:?}"))),
        }
    }
    Ok(out)
}

/// `YYYY-MM-DDThh:mm:ssZ` of a time plus some days.
fn plus_days(t: &str, days: i64) -> Result<String, Fail> {
    let z = seconds(t)?.div_euclid(86_400) + days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + i64::from(month <= 2);
    Ok(format!("{year:04}-{month:02}-{day:02}{}", t.get(10..).unwrap_or("T00:00:00Z")))
}

/// REQ-003 to REQ-006: the feed payload that announces a release. A supported lts line without an entry
/// is refused: installed programs take a line that the feed does not list for ended. Only the operator
/// can say that it does end ([`FeedInputs::line_ends`]).
pub fn feed(i: &FeedInputs<'_>) -> Result<Vec<u8>, Fail> {
    let channel = i.channel.name();
    let manifest = json(i.manifest)?;
    let m = as_obj(&manifest, "manifest")?;
    if string(m, "channel", "manifest")? != channel {
        return Err(bad(format!("the manifest is not one of channel {channel}")));
    }
    let own_key = if i.channel == Channel::Nightly { "nightly" } else { "release" };
    let release = latest(m, own_key)?;
    let version = version_of(&release, "manifest")?;
    let published = i.published_at.to_string();
    if !is_valid_time(&published) {
        return Err(bad("--published-at must be YYYY-MM-DDThh:mm:ssZ"));
    }
    let released = time(m, "date", "manifest")?;
    if seconds(&published)? < seconds(&released)? {
        return refused(format!("FEED-TIME {published} is before the release of {released}"));
    }

    let previous = i.previous.map(json).transpose()?;
    let previous = previous.as_ref().map(|p| as_obj(p, "previous feed")).transpose()?;
    let mut before = 0u32;
    if let Some(p) = previous {
        if string(p, "channel", "previous feed")? != channel {
            return Err(bad(format!("the previous feed is not one of channel {channel}")));
        }
        before = match p.get("sequence") {
            Some(CValue::Num(n)) if n.fract() == 0.0 && *n >= 1.0 && *n < f64::from(u32::MAX) => *n as u32,
            _ => return Err(bad("previous feed: `sequence` must be a positive number")),
        };
        let last = time(p, "published_at", "previous feed")?;
        if seconds(&published)? < seconds(&last)? {
            return refused(format!("FEED-TIME {published} is before the previous feed of {last}"));
        }
    }
    let sequence = i.sequence.unwrap_or(before.saturating_add(1));
    if sequence <= before {
        return refused(format!("FEED-SEQUENCE {sequence}<={before}"));
    }
    // An older release than the announced one, or the same version with other files.
    let step_back = |old: &CValue| -> Result<(), Fail> {
        let v = version_of(old, "previous feed")?;
        let files = |r: &CValue| match r {
            CValue::Obj(o) => o.get("artefacts").cloned(),
            _ => None,
        };
        match v.precedence(&version) {
            Ordering::Greater => refused(format!("FEED-OLDER {version}<{v}")),
            Ordering::Equal if files(old) != files(&release) => refused(format!("FEED-CHANGED {version}")),
            _ => Ok(()),
        }
    };
    let days = if i.channel == Channel::Nightly { 14 } else { 365 };
    let mut out = vec![
        ("channel", text(channel)),
        ("expires_at", text(&plus_days(&published, days)?)),
        ("published_at", text(&published)),
        ("schema_version", CValue::Num(1.0)),
        ("sequence", CValue::Num(f64::from(sequence))),
        ("signing_key", text(own_key)),
    ];
    if i.channel == Channel::Lts {
        let path = i.lts_lines.ok_or_else(|| bad("the lts feed needs --lts-lines"))?;
        let supported = supported_lines(path, &published)?;
        let own = (version.major, version.minor);
        if !supported.contains(&own) {
            return refused(format!("FEED-LTS-LINE {}.{}", own.0, own.1));
        }
        let mut lines = BTreeMap::new();
        if let Some(p) = previous {
            for row in list(p.get("lines"), "previous feed: `lines`")? {
                let row = as_obj(row, "previous feed: a line")?;
                let old = row.get("latest").ok_or_else(|| bad("previous feed: a line has no `latest`"))?;
                let v = version_of(old, "previous feed")?;
                if (v.major, v.minor) == own {
                    step_back(old)?;
                }
                if supported.contains(&(v.major, v.minor)) {
                    lines.insert((v.major, v.minor), old.clone());
                }
            }
        }
        lines.insert(own, release);
        let absent = supported.iter().filter(|l| !lines.contains_key(l)).map(|(a, b)| format!("{a}.{b}"));
        let absent: BTreeSet<String> = absent.collect();
        if let Some(wrong) = i.line_ends.difference(&absent).next() {
            return Err(bad(format!("--line-ends {wrong}: not a supported line without an entry")));
        }
        let forgotten: Vec<String> = absent.difference(&i.line_ends).map(|l| format!("FEED-LINE-ABSENT {l}")).collect();
        if !forgotten.is_empty() {
            return Err(Fail::Refused(forgotten));
        }
        let row = |((a, b), latest): ((u64, u64), CValue)| {
            object(vec![("latest", latest), ("line", text(&format!("{a}.{b}")))])
        };
        out.push(("lines", CValue::Arr(lines.into_iter().map(row).collect())));
    } else {
        if let Some(p) = previous {
            step_back(p.get("latest").ok_or_else(|| bad("previous feed: no `latest`"))?)?;
        }
        out.push(("latest", release));
    }
    bytes(&object(out))
}

// ------------------------------------------------------------------ command line

/// The options of a command: each of `with_value` takes a value, each of `alone` none.
fn options<'a>(args: &'a [String], with_value: &[&str], alone: &[&str]) -> Result<BTreeMap<&'a str, &'a str>, Fail> {
    let mut out = BTreeMap::new();
    let mut it = args.iter().map(String::as_str);
    while let Some(key) = it.next() {
        let value = if alone.contains(&key) {
            ""
        } else if with_value.contains(&key) {
            it.next().ok_or_else(|| bad(format!("{key} needs a value")))?
        } else {
            return Err(bad(format!("unknown option {key}\n{USAGE}")));
        };
        if out.insert(key, value).is_some() {
            return Err(bad(format!("{key} is given twice")));
        }
    }
    Ok(out)
}

/// `rel promote-check`, `rel manifest` and `rel feed`; `args` begins with the subcommand.
pub fn cli(args: &[String]) -> ExitCode {
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fail::Refused(lines)) => {
            lines.iter().for_each(|l| eprintln!("{l}"));
            ExitCode::from(1)
        }
        Err(Fail::Input(why)) => {
            eprintln!("INPUT-PARSE: {why}");
            ExitCode::from(2)
        }
    }
}

fn run(args: &[String]) -> Result<(), Fail> {
    let (sub, rest) = args.split_first().ok_or_else(|| bad(USAGE))?;
    let write =
        |out: &str, name: &str, bytes: Vec<u8>| input::write_files(&PathBuf::from(out), &[(name, bytes)]).map_err(bad);
    match sub.as_str() {
        "promote-check" => {
            let o = options(rest, &["--tag", "--history", "--issues"], &[])?;
            let need = |k: &str| o.get(k).copied().ok_or_else(|| bad(format!("missing {k}\n{USAGE}")));
            let tag = need("--tag")?;
            promote_check(tag, &json(Path::new(need("--history")?))?, &json(Path::new(need("--issues")?))?)?;
            println!("promote-check: {tag} may become stable");
            Ok(())
        }
        "manifest" => {
            let keys = ["--artefacts", "--plan", "--release", "--venues", "--key-class", "--out"];
            let o = options(rest, &keys, &[])?;
            let need = |k: &str| o.get(k).copied().ok_or_else(|| bad(format!("missing {k}\n{USAGE}")));
            let inputs = ManifestInputs {
                artefacts: Path::new(need("--artefacts")?),
                plan: Path::new(need("--plan")?),
                release: Path::new(need("--release")?),
                venues: Path::new(need("--venues")?),
                key_class: o.get("--key-class").copied(),
            };
            write(need("--out")?, MANIFEST_FILE, manifest(&inputs)?)
        }
        "feed" => {
            let keys = [
                "--channel",
                "--manifest",
                "--previous",
                "--published-at",
                "--lts-lines",
                "--line-ends",
                "--sequence",
                "--out",
            ];
            let o = options(rest, &keys, &["--first"])?;
            let need = |k: &str| o.get(k).copied().ok_or_else(|| bad(format!("missing {k}\n{USAGE}")));
            // A forgotten previous feed would start again at sequence 1, which every installed
            // program refuses as a rollback.
            if o.contains_key("--previous") == o.contains_key("--first") {
                return Err(bad("give either --previous <feed.json> or --first"));
            }
            let channel = need("--channel")?;
            let sequence =
                o.get("--sequence").map(|s| s.parse::<u32>().map_err(|_| bad("--sequence must be a number")));
            let inputs = FeedInputs {
                channel: Channel::parse(channel).ok_or_else(|| bad(format!("unknown channel {channel:?}")))?,
                manifest: Path::new(need("--manifest")?),
                previous: o.get("--previous").map(|p| Path::new(*p)),
                lts_lines: o.get("--lts-lines").map(|p| Path::new(*p)),
                line_ends: o
                    .get("--line-ends")
                    .map_or_else(BTreeSet::new, |l| l.split(',').map(str::to_string).collect()),
                published_at: need("--published-at")?,
                sequence: sequence.transpose()?,
            };
            if !inputs.line_ends.is_empty() && inputs.channel != Channel::Lts {
                return Err(bad("--line-ends is for the lts feed"));
            }
            write(need("--out")?, &format!("{channel}.json"), feed(&inputs)?)
        }
        other => Err(bad(format!("unknown subcommand {other:?}\n{USAGE}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_added_across_a_leap_day() {
        assert_eq!(plus_days("2027-12-01T10:20:30Z", 365).as_deref(), Ok("2028-11-30T10:20:30Z"));
        assert_eq!(plus_days("2026-12-22T00:00:00Z", 14).as_deref(), Ok("2027-01-05T00:00:00Z"));
    }

    #[test]
    fn urls_are_plain_https() {
        let o = |u: &str| Obj::from([("u".to_string(), text(u))]);
        assert!(https(&o("https://example.org/a"), "u", "t").is_ok());
        for u in ["http://example.org/", "https://", "https://a/?q=1", "https://a/#x"] {
            assert!(https(&o(u), "u", "t").is_err(), "{u}");
        }
    }
}
