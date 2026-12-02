//! Keeps the `cargo deny` advisory exceptions scoped (decisions D-044 and D-057).
//!
//! `deny.toml` ignores four "unmaintained" advisories (not vulnerabilities) scoped strictly to
//! the UI spike crates: `fid-spike-ui` (`VIZ.SHELL.SPKTREE`, D-044) and `fid-spike-gpui`
//! (`VIZ.SHELL.SPKGPUI`, D-057, `ttf-parser` only). This check fails closed when that stops
//! being true:
//!
//! - `unlisted_ignore`: `deny.toml` ignores an advisory that is not in [`EXCEPTIONS`]; any new
//!   ignore needs its own entry here and its own decision, never a widened one;
//! - `bad_reason`: an ignore entry has no `reason`, or its reason does not name the crate, the
//!   allowed `only via ...` root(s) and required dependency crate(s) from [`Exception::scopes`],
//!   `unmaintained, not a vulnerability` and one `expires YYYY-MM-DD` date;
//! - `expired`: the expiry date has passed (today is later than it), or it is later than
//!   [`LATEST_EXPIRY`];
//! - `egui_upgraded`: for exceptions with [`Exception::ends_on_egui_upgrade`], the graph holds
//!   egui 0.34 or later, which ends those D-044 exceptions ("2027-03-01 or the egui >= 0.34
//!   upgrade, whichever comes first");
//! - `escaped_scope`: a workspace crate outside an advisory's allowed roots reaches that
//!   advisory's crate(s), directly or transitively, through normal, build or dev dependencies
//!   (evaluated per allowed-root set so `fid-spike-gpui` can never reach the `zbus` crates);
//! - `stale_ignore`: an advisory crate is no longer in the graph, so its ignore can go;
//! - `bypass_path`: an allowed spike root reaches an advisory crate without going through the
//!   dependency crate granted for that root (`epaint` for `fid-spike-ui` and `gpui-fast` for
//!   `fid-spike-gpui` on `ttf-parser`; `accesskit_unix` for `fid-spike-ui` on the zbus crates);
//! - `relaxed_config`: `[advisories]` holds a key other than `version`, `yanked` and `ignore`,
//!   `yanked` is not `"deny"`, `[graph]` holds a key other than `all-features`, or
//!   `all-features` is not `true`. So `unmaintained`/`unsound` scope changes, `exclude`,
//!   `exclude-dev` or `targets` cannot slip in beside the exceptions.
//!
//! The date is the later of the system date and any override ([`effective_today`]): an
//! override can only move it forward, never keep an expired exception alive.
//!
//! The graph must be resolved for all targets and all features ([`Graph::load_all_targets`]):
//! `zvariant` and friends only appear on Linux, through `accesskit_unix`.

use super::Graph;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Allowed `(workspace_root, required_via_crate)` scope entry.
pub type ScopePath = (&'static str, &'static str);

/// One scoped unmaintained-advisory exception (decisions D-044 and D-057).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exception {
    pub id: &'static str,
    pub crates: &'static [&'static str],
    pub scopes: &'static [ScopePath],
    pub ends_on_egui_upgrade: bool,
}

/// Workspace crates that may hold scoped advisory exceptions (D-044, D-057).
/// Each entry in [`EXCEPTIONS`] restricts which subset of these roots may reach its crates.
pub const ALLOWED_ROOTS: &[&str] = &["fid-spike-ui", "fid-spike-gpui"];

/// The latest expiry any exception may carry (D-044, kept unchanged by D-057).
pub const LATEST_EXPIRY: Date = Date { y: 2027, m: 3, d: 1 };

/// Exceptions with [`Exception::ends_on_egui_upgrade`] end when egui reaches this (major, minor) version.
pub const EGUI_END: (u64, u64) = (0, 34);

/// Advisory ID, the crates it names, the per-root `(allowed_root, via)` paths it permits, and
/// whether an `egui >= EGUI_END` upgrade ends it. Each entry is decided separately (D-044, D-057).
pub const EXCEPTIONS: &[Exception] = &[
    Exception {
        id: "RUSTSEC-2026-0192",
        crates: &["ttf-parser"],
        scopes: &[("fid-spike-ui", "epaint"), ("fid-spike-gpui", "gpui-fast")],
        ends_on_egui_upgrade: true,
    },
    Exception {
        id: "RUSTSEC-2026-0370",
        crates: &["zvariant"],
        scopes: &[("fid-spike-ui", "accesskit_unix")],
        ends_on_egui_upgrade: true,
    },
    Exception {
        id: "RUSTSEC-2026-0371",
        crates: &["zbus_names"],
        scopes: &[("fid-spike-ui", "accesskit_unix")],
        ends_on_egui_upgrade: true,
    },
    Exception {
        id: "RUSTSEC-2026-0372",
        crates: &["zvariant_derive"],
        scopes: &[("fid-spike-ui", "accesskit_unix")],
        ends_on_egui_upgrade: true,
    },
];

/// Keys allowed in `[advisories]` and `[graph]`; anything else is a `relaxed_config` finding.
pub const ADVISORIES_KEYS: &[&str] = &["version", "yanked", "ignore"];
pub const GRAPH_KEYS: &[&str] = &["all-features"];

/// The date the check uses: the later of the system date and an optional override. An override
/// can make the check stricter (test a future date) but never older than the clock.
pub fn effective_today(system: Date, override_date: Option<Date>) -> Date {
    match override_date {
        Some(d) if d > system => d,
        _ => system,
    }
}

/// A calendar date (proleptic Gregorian), ordered by (year, month, day).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub y: i64,
    pub m: u32,
    pub d: u32,
}

impl Date {
    /// Parses exactly `YYYY-MM-DD` with a valid month and day.
    pub fn parse(s: &str) -> Option<Date> {
        let b = s.as_bytes();
        if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
            return None;
        }
        let digits = |r: std::ops::Range<usize>| -> Option<u32> {
            let part = s.get(r)?;
            if !part.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        };
        let y = i64::from(digits(0..4)?);
        let m = digits(5..7)?;
        let d = digits(8..10)?;
        if !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m) {
            return None;
        }
        Some(Date { y, m, d })
    }

    /// The UTC date of `days` days after 1970-01-01 (H. Hinnant's `civil_from_days`).
    pub fn from_unix_days(days: i64) -> Date {
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + i64::from(m <= 2);
        Date { y, m: m as u32, d: d as u32 }
    }
}

impl std::fmt::Display for Date {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.y, self.m, self.d)
    }
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// One `[advisories] ignore` entry of `deny.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ignore {
    pub id: String,
    /// `None` for a bare-string entry or a table without `reason`.
    pub reason: Option<String>,
}

/// Reads `[advisories] ignore` from `deny.toml`. Duplicate IDs and malformed entries are errors.
pub fn parse_ignores(deny_toml: &str) -> Result<Vec<Ignore>, String> {
    let t = deny_toml.parse::<toml::Table>().map_err(|e| format!("deny.toml: {e}"))?;
    let Some(adv) = t.get("advisories") else { return Ok(Vec::new()) };
    let adv = adv.as_table().ok_or("deny.toml: [advisories] is not a table")?;
    let Some(list) = adv.get("ignore") else { return Ok(Vec::new()) };
    let list = list.as_array().ok_or("deny.toml: advisories.ignore is not an array")?;
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for v in list {
        let ig = match v {
            toml::Value::String(id) => Ignore { id: id.clone(), reason: None },
            toml::Value::Table(e) => {
                let id = e.get("id").and_then(toml::Value::as_str).ok_or("deny.toml: ignore entry without id")?;
                let reason = match e.get("reason") {
                    None => None,
                    Some(r) => Some(r.as_str().ok_or("deny.toml: ignore reason is not a string")?.to_string()),
                };
                Ignore { id: id.to_string(), reason }
            }
            _ => return Err("deny.toml: ignore entry is neither a string nor a table".into()),
        };
        if !seen.insert(ig.id.clone()) {
            return Err(format!("deny.toml: duplicate ignore {}", ig.id));
        }
        out.push(ig);
    }
    Ok(out)
}

/// The single `expires YYYY-MM-DD` date in a reason, if there is exactly one and it is valid.
pub fn expiry(reason: &str) -> Option<Date> {
    let mut found = None;
    for (i, _) in reason.match_indices("expires ") {
        let rest = reason.get(i + "expires ".len()..)?;
        let date = Date::parse(rest.get(..10)?)?;
        if found.replace(date).is_some() {
            return None;
        }
    }
    found
}

fn version_of(v: &str) -> Option<(u64, u64)> {
    let mut it = v.split('.');
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
}

/// First path (crate names) from `root` to a crate named in `targets`, over every resolved
/// edge (dev-dependencies included), visiting dependencies in (name, ID) order and never
/// entering a crate named in `avoid`.
fn first_path(g: &Graph, root: &str, targets: &BTreeSet<&str>, avoid: &BTreeSet<&str>) -> Option<Vec<String>> {
    let name = |id: &str| g.names.get(id).cloned().unwrap_or_else(|| id.to_string());
    let mut parent: BTreeMap<&str, &str> = BTreeMap::new();
    let mut seen: BTreeSet<&str> = BTreeSet::from([root]);
    let mut queue: VecDeque<&str> = VecDeque::from([root]);
    while let Some(node) = queue.pop_front() {
        let mut next: Vec<&str> = g.edges.get(node).into_iter().flatten().map(|e| e.to.as_str()).collect();
        next.sort_by_key(|id| (name(id), id.to_string()));
        for n in next {
            if avoid.contains(name(n).as_str()) || !seen.insert(n) {
                continue;
            }
            parent.insert(n, node);
            if targets.contains(name(n).as_str()) {
                let mut path = vec![name(n)];
                let mut cur = n;
                while let Some(&p) = parent.get(cur) {
                    path.push(name(p));
                    cur = p;
                }
                path.reverse();
                return Some(path);
            }
            queue.push_back(n);
        }
    }
    None
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

/// True if `needle` occurs in `haystack` without an ASCII crate-identifier byte (`[A-Za-z0-9_-]`)
/// directly adjacent to an identifier byte at the start or end of `needle`.
fn contains_token(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let bytes = haystack.as_bytes();
    let nbytes = needle.as_bytes();
    let check_left = nbytes.first().is_some_and(|&b| is_ident_byte(b));
    let check_right = nbytes.last().is_some_and(|&b| is_ident_byte(b));
    for (start, _) in haystack.match_indices(needle) {
        let end = start + needle.len();
        let left_ok = !check_left || start.checked_sub(1).and_then(|i| bytes.get(i)).is_none_or(|&b| !is_ident_byte(b));
        let right_ok = !check_right || bytes.get(end).is_none_or(|&b| !is_ident_byte(b));
        if left_ok && right_ok {
            return true;
        }
    }
    false
}

fn check_reason(id: &str, reason: &str, ex: &Exception, today: Date, out: &mut BTreeSet<String>) {
    if !reason.contains("unmaintained, not a vulnerability") {
        out.insert(format!("{id}: bad_reason lacks \"unmaintained, not a vulnerability\""));
    }
    if ex.crates.is_empty() {
        out.insert(format!("{id}: bad_reason exception names no crates"));
    }
    for &c in ex.crates {
        if !contains_token(reason, c) {
            out.insert(format!("{id}: bad_reason does not name {c}"));
        }
    }
    match ex.scopes {
        [] => {
            out.insert(format!("{id}: bad_reason exception has no allowed scopes"));
        }
        [(root, via)] => {
            let need = format!("only via {root}");
            if !contains_token(reason, &need) {
                out.insert(format!("{id}: bad_reason lacks \"{need}\""));
            }
            if !contains_token(reason, via) {
                out.insert(format!("{id}: bad_reason does not name {via}"));
            }
        }
        scopes => {
            if !contains_token(reason, "only via ") {
                out.insert(format!("{id}: bad_reason lacks \"only via \""));
            }
            for &(root, via) in scopes {
                if !contains_token(reason, root) {
                    out.insert(format!("{id}: bad_reason does not name {root}"));
                }
                if !contains_token(reason, via) {
                    out.insert(format!("{id}: bad_reason does not name {via}"));
                }
            }
        }
    }
    match expiry(reason) {
        None => {
            out.insert(format!("{id}: bad_reason needs exactly one \"expires YYYY-MM-DD\""));
        }
        Some(exp) => {
            if exp > LATEST_EXPIRY {
                out.insert(format!("{id}: expired date {exp} is past the D-044 limit {LATEST_EXPIRY}"));
            }
            if today > exp {
                out.insert(format!("{id}: expired on {exp} (today {today})"));
            }
        }
    }
}

fn check_bypass_paths(id: &str, ex: &Exception, g: &Graph, out: &mut BTreeSet<String>) {
    let only: BTreeSet<&str> = ex.crates.iter().copied().collect();
    if only.is_empty() {
        return;
    }
    let mut vias_by_root: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for &(allowed_root, via) in ex.scopes {
        vias_by_root.entry(allowed_root).or_default().insert(via);
    }
    for (allowed_root, vias) in &vias_by_root {
        let mut matching: Vec<&str> = g
            .members
            .iter()
            .filter(|member_id| g.names.get(*member_id).is_some_and(|n| n == allowed_root))
            .map(String::as_str)
            .collect();
        matching.sort_unstable();
        let via_label = vias.iter().copied().collect::<Vec<_>>().join(" or ");
        for root in matching {
            if let Some(path) = first_path(g, root, &only, vias) {
                out.insert(format!("{id}: bypass_path {} (must go through {via_label})", path.join(" -> ")));
            }
        }
    }
}

/// Checks `deny.toml`'s ignores against [`EXCEPTIONS`], the date `today` and the graph.
/// Returns sorted findings, one per line: `<advisory or crate>: <rule> <detail>`.
pub fn check(deny_toml: &str, g: &Graph, today: Date) -> Result<Vec<String>, String> {
    check_with(deny_toml, g, today, EXCEPTIONS)
}

/// Checks `deny.toml`'s ignores against an explicit `exceptions` table, the date `today` and
/// the graph. Returns sorted findings, one per line: `<advisory or crate>: <rule> <detail>`.
pub fn check_with(deny_toml: &str, g: &Graph, today: Date, exceptions: &[Exception]) -> Result<Vec<String>, String> {
    let ignores = parse_ignores(deny_toml)?;
    let mut table: BTreeMap<&str, &Exception> = BTreeMap::new();
    for ex in exceptions {
        if table.insert(ex.id, ex).is_some() {
            return Err(format!("deny_scope: duplicate exception {}", ex.id));
        }
    }
    let mut out = BTreeSet::new();
    relaxed_config(deny_toml, &mut out)?;
    let present: BTreeSet<&str> = g.names.values().map(String::as_str).collect();

    let egui: Vec<(u64, u64)> = g
        .names
        .iter()
        .filter(|(_, n)| *n == "egui")
        .filter_map(|(id, _)| g.versions.get(id))
        .filter_map(|v| version_of(v.as_str()))
        .collect();

    let mut scope_groups: BTreeMap<BTreeSet<&str>, BTreeSet<&str>> = BTreeMap::new();
    for ig in &ignores {
        let Some(&ex) = table.get(ig.id.as_str()) else {
            out.insert(format!("{}: unlisted_ignore not in fid_xtask::deny_scope::EXCEPTIONS", ig.id));
            continue;
        };
        let allowed_roots: BTreeSet<&str> = ex.scopes.iter().map(|&(root, _)| root).collect();
        scope_groups.entry(allowed_roots).or_default().extend(ex.crates.iter().copied());

        match &ig.reason {
            None => {
                out.insert(format!("{}: bad_reason missing", ig.id));
            }
            Some(reason) => {
                check_reason(&ig.id, reason, ex, today, &mut out);
            }
        }
        if ex.ends_on_egui_upgrade && egui.iter().any(|v| *v >= EGUI_END) {
            out.insert(format!("{}: egui_upgraded egui >= {}.{} is in the graph", ig.id, EGUI_END.0, EGUI_END.1));
        }
        for &c in ex.crates {
            if !present.contains(c) {
                out.insert(format!("{c}: stale_ignore {} names a crate no longer in the graph", ig.id));
            }
        }
        check_bypass_paths(&ig.id, ex, g, &mut out);
    }

    if !scope_groups.is_empty() {
        let mut roots: Vec<(&str, &str)> =
            g.members.iter().map(|id| (g.names.get(id).map(String::as_str).unwrap_or(id), id.as_str())).collect();
        roots.sort();
        for (allowed_roots, group_targets) in &scope_groups {
            if group_targets.is_empty() {
                continue;
            }
            for &(root_name, root_id) in &roots {
                if allowed_roots.contains(root_name) {
                    continue;
                }
                if let Some(path) = first_path(g, root_id, group_targets, &BTreeSet::new()) {
                    out.insert(format!("{root_name}: escaped_scope {}", path.join(" -> ")));
                }
            }
        }
    }
    Ok(out.into_iter().collect())
}

/// `relaxed_config` findings: unknown keys in `[advisories]` or `[graph]`, `yanked` other than
/// `"deny"`, or `all-features` other than `true` (a missing key counts as relaxed).
fn relaxed_config(deny_toml: &str, out: &mut BTreeSet<String>) -> Result<(), String> {
    let t = deny_toml.parse::<toml::Table>().map_err(|e| format!("deny.toml: {e}"))?;
    let empty = toml::Table::new();
    let section = |name: &str| section_of(&t, &empty, name);
    for (name, allowed) in [("advisories", ADVISORIES_KEYS), ("graph", GRAPH_KEYS)] {
        for key in section(name)?.keys() {
            if !allowed.contains(&key.as_str()) {
                out.insert(format!(
                    "deny.toml: relaxed_config {name}.{key} is not allowed beside the D-044 exceptions"
                ));
            }
        }
    }
    if section("advisories")?.get("yanked").and_then(toml::Value::as_str) != Some("deny") {
        out.insert("deny.toml: relaxed_config advisories.yanked must be \"deny\"".to_string());
    }
    if section("graph")?.get("all-features").and_then(toml::Value::as_bool) != Some(true) {
        out.insert("deny.toml: relaxed_config graph.all-features must be true".to_string());
    }
    Ok(())
}

fn section_of<'a>(t: &'a toml::Table, empty: &'a toml::Table, name: &str) -> Result<&'a toml::Table, String> {
    match t.get(name) {
        None => Ok(empty),
        Some(v) => v.as_table().ok_or_else(|| format!("deny.toml: [{name}] is not a table")),
    }
}
