//! D-044 and D-057: the `cargo deny` advisory exceptions for the egui and GPUI spikes stay
//! scoped and dated.
//!
//! `real_workspace_*` checks this repository's `deny.toml` against its resolved graph (all
//! targets, all features) and today's date; the other tests pin each rule on hand-built
//! `cargo metadata` graphs. `FID_DENY_TODAY=YYYY-MM-DD` can only move the date later than the
//! system clock (`effective_today`), never keep an expired exception alive.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::deny_scope::{
    check, check_with, effective_today, expiry, parse_ignores, Date, Exception, ALLOWED_ROOTS, EXCEPTIONS,
    LATEST_EXPIRY,
};
use fid_xtask::Graph;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Today: the later of the system clock (UTC) and `FID_DENY_TODAY`, when set.
fn today() -> Date {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let system = Date::from_unix_days(i64::try_from(secs / 86_400).unwrap());
    let over = std::env::var("FID_DENY_TODAY")
        .ok()
        .map(|s| Date::parse(s.trim()).unwrap_or_else(|| panic!("FID_DENY_TODAY={s:?} is not YYYY-MM-DD")));
    effective_today(system, over)
}

#[test]
fn real_workspace_exceptions_are_scoped_and_unexpired() {
    let deny = std::fs::read_to_string(root().join("deny.toml")).unwrap();
    let g = Graph::load_all_targets(&root(), true).unwrap();
    let findings = check(&deny, &g, today()).unwrap();
    assert!(findings.is_empty(), "deny.toml exceptions (D-044/D-057) no longer hold:\n{}", findings.join("\n"));
}

#[test]
fn real_deny_toml_ignores_exactly_the_listed_advisories() {
    let deny = std::fs::read_to_string(root().join("deny.toml")).unwrap();
    let ids: Vec<String> = parse_ignores(&deny).unwrap().into_iter().map(|i| i.id).collect();
    let want: Vec<String> = EXCEPTIONS.iter().map(|ex| ex.id.to_string()).collect();
    assert_eq!(ids, want);
    for ig in parse_ignores(&deny).unwrap() {
        assert_eq!(expiry(ig.reason.as_deref().unwrap()), Some(LATEST_EXPIRY), "{}", ig.id);
    }
}

// ---- hand-built graphs ----

/// A `cargo metadata` document: packages (name, version), workspace members (names), and
/// edges (from, to, kind) where kind is "normal", "dev" or "build".
fn metadata(pkgs: &[(&str, &str)], members: &[&str], edges: &[(&str, &str, &str)]) -> Vec<u8> {
    let id = |n: &str| format!("{n} 0.0.0 (test)");
    let packages: Vec<String> = pkgs
        .iter()
        .map(|(n, v)| format!(r#"{{"id":"{}","name":"{n}","version":"{v}","dependencies":[]}}"#, id(n)))
        .collect();
    let members: Vec<String> = members.iter().map(|n| format!(r#""{}""#, id(n))).collect();
    let nodes: Vec<String> = pkgs
        .iter()
        .map(|(n, _)| {
            let deps: Vec<String> = edges
                .iter()
                .filter(|(f, _, _)| f == n)
                .map(|(_, t, k)| {
                    let kind = if *k == "normal" { "null".to_string() } else { format!(r#""{k}""#) };
                    format!(r#"{{"pkg":"{}","dep_kinds":[{{"kind":{kind}}}]}}"#, id(t))
                })
                .collect();
            format!(r#"{{"id":"{}","deps":[{}]}}"#, id(n), deps.join(","))
        })
        .collect();
    format!(
        r#"{{"packages":[{}],"workspace_members":[{}],"resolve":{{"nodes":[{}]}}}}"#,
        packages.join(","),
        members.join(","),
        nodes.join(",")
    )
    .into_bytes()
}

const PKGS: &[(&str, &str)] = &[
    ("fid-spike-ui", "0.0.1"),
    ("fid-hal-idl", "0.0.1"),
    ("fid-cli", "0.0.1"),
    ("egui", "0.33.3"),
    ("egui-winit", "0.33.3"),
    ("epaint", "0.33.3"),
    ("ttf-parser", "0.25.1"),
    ("accesskit_unix", "0.17.2"),
    ("zbus", "5.19.0"),
    ("zbus_names", "4.3.5"),
    ("zvariant", "5.15.1"),
    ("zvariant_derive", "5.15.1"),
];
const MEMBERS: &[&str] = &["fid-spike-ui", "fid-hal-idl", "fid-cli"];
const EDGES: &[(&str, &str, &str)] = &[
    ("fid-spike-ui", "fid-hal-idl", "normal"),
    ("fid-spike-ui", "egui", "dev"),
    ("fid-spike-ui", "egui-winit", "dev"),
    ("fid-cli", "fid-hal-idl", "normal"),
    ("egui", "epaint", "normal"),
    ("epaint", "ttf-parser", "normal"),
    ("egui-winit", "egui", "normal"),
    ("egui-winit", "accesskit_unix", "normal"),
    ("accesskit_unix", "zbus", "normal"),
    ("zbus", "zbus_names", "normal"),
    ("zbus", "zvariant", "normal"),
    ("zbus_names", "zvariant", "normal"),
    ("zvariant", "zvariant_derive", "build"),
];

fn entry(id: &str, crate_name: &str, expires: &str) -> String {
    format!(
        "    {{ id = \"{id}\", reason = \"{crate_name}: only via fid-spike-ui -> egui; unmaintained, not a vulnerability. D-044: expires {expires} or the egui >= 0.34 upgrade.\" }},\n"
    )
}

fn entry_for(ex: &Exception, expires: &str) -> String {
    let crate_name = ex.crates[0];
    let paths: Vec<String> = ex.scopes.iter().map(|(root, via)| format!("{root} -> {via}")).collect();
    format!(
        "    {{ id = \"{}\", reason = \"{crate_name}: only via {}; unmaintained, not a vulnerability. D-044/D-057: expires {expires}.\" }},\n",
        ex.id,
        paths.join(" or "),
    )
}

/// The non-ignore part of a compliant deny.toml.
const HEAD: &str = "[graph]\nall-features = true\n\n[advisories]\nversion = 2\nyanked = \"deny\"\n";

fn deny(expires: &str) -> String {
    deny_for(EXCEPTIONS, expires)
}

fn deny_for(exceptions: &[Exception], expires: &str) -> String {
    let mut s = format!("{HEAD}ignore = [\n");
    for ex in exceptions {
        s += &entry_for(ex, expires);
    }
    s + "]\n"
}

fn graph(pkgs: &[(&str, &str)], edges: &[(&str, &str, &str)]) -> Graph {
    graph_with(pkgs, MEMBERS, edges)
}

fn graph_with(pkgs: &[(&str, &str)], members: &[&str], edges: &[(&str, &str, &str)]) -> Graph {
    Graph::from_metadata(&metadata(pkgs, members, edges)).unwrap()
}

const DAY: Date = Date { y: 2026, m: 11, d: 19 };

#[test]
fn clean_graph_has_no_findings() {
    assert_eq!(check(&deny("2027-03-01"), &graph(PKGS, EDGES), DAY).unwrap(), Vec::<String>::new());
    // The last valid day is still fine.
    assert_eq!(check(&deny("2027-03-01"), &graph(PKGS, EDGES), LATEST_EXPIRY).unwrap(), Vec::<String>::new());
}

#[test]
fn another_workspace_crate_reaching_an_advisory_crate_fails() {
    let mut edges = EDGES.to_vec();
    edges.push(("fid-hal-idl", "zbus", "normal"));
    let got = check(&deny("2027-03-01"), &graph(PKGS, &edges), DAY).unwrap();
    assert_eq!(
        got,
        [
            // The spike reaches fid-hal-idl too, so its path now also skips accesskit_unix.
            "RUSTSEC-2026-0370: bypass_path fid-spike-ui -> fid-hal-idl -> zbus -> zvariant (must go through accesskit_unix)",
            "RUSTSEC-2026-0371: bypass_path fid-spike-ui -> fid-hal-idl -> zbus -> zbus_names (must go through accesskit_unix)",
            "RUSTSEC-2026-0372: bypass_path fid-spike-ui -> fid-hal-idl -> zbus -> zvariant -> zvariant_derive (must go through accesskit_unix)",
            "fid-cli: escaped_scope fid-cli -> fid-hal-idl -> zbus -> zbus_names",
            "fid-hal-idl: escaped_scope fid-hal-idl -> zbus -> zbus_names",
        ]
    );
}

#[test]
fn dev_and_build_edges_count() {
    let mut edges = EDGES.to_vec();
    edges.push(("fid-cli", "epaint", "dev"));
    let got = check(&deny("2027-03-01"), &graph(PKGS, &edges), DAY).unwrap();
    assert_eq!(got, ["fid-cli: escaped_scope fid-cli -> epaint -> ttf-parser"]);
    let mut edges = EDGES.to_vec();
    edges.push(("fid-cli", "zvariant_derive", "build"));
    let got = check(&deny("2027-03-01"), &graph(PKGS, &edges), DAY).unwrap();
    assert_eq!(got, ["fid-cli: escaped_scope fid-cli -> zvariant_derive"]);
}

#[test]
fn depending_on_the_spike_itself_fails() {
    let mut edges = EDGES.to_vec();
    edges.push(("fid-cli", "fid-spike-ui", "dev"));
    let got = check(&deny("2027-03-01"), &graph(PKGS, &edges), DAY).unwrap();
    assert_eq!(
        got,
        [
            "fid-cli: escaped_scope fid-cli -> fid-spike-ui -> egui -> epaint -> ttf-parser",
            "fid-cli: escaped_scope fid-cli -> fid-spike-ui -> egui-winit -> accesskit_unix -> zbus -> zbus_names",
        ]
    );
}

#[test]
fn passed_expiry_fails() {
    let after = Date { y: 2027, m: 3, d: 2 };
    let got = check(&deny("2027-03-01"), &graph(PKGS, EDGES), after).unwrap();
    let want: Vec<String> =
        EXCEPTIONS.iter().map(|ex| format!("{}: expired on 2027-03-01 (today 2027-03-02)", ex.id)).collect();
    assert_eq!(got, want);
}

#[test]
fn expiry_past_the_limit_fails() {
    let got = check(&deny("2027-03-02"), &graph(PKGS, EDGES), DAY).unwrap();
    let want: Vec<String> = EXCEPTIONS
        .iter()
        .map(|ex| format!("{}: expired date 2027-03-02 is past the D-044 limit 2027-03-01", ex.id))
        .collect();
    assert_eq!(got, want);
}

#[test]
fn egui_034_ends_every_exception() {
    let pkgs: Vec<(&str, &str)> = PKGS.iter().map(|&(n, v)| if n == "egui" { (n, "0.34.0") } else { (n, v) }).collect();
    let got = check(&deny("2027-03-01"), &graph(&pkgs, EDGES), DAY).unwrap();
    let want: Vec<String> =
        EXCEPTIONS.iter().map(|ex| format!("{}: egui_upgraded egui >= 0.34 is in the graph", ex.id)).collect();
    assert_eq!(got, want);
}

#[test]
fn unlisted_ignore_fails() {
    let d = deny("2027-03-01").strip_suffix("]\n").unwrap().to_string()
        + &entry("RUSTSEC-2026-9999", "wgpu", "2027-03-01")
        + "]\n";
    let got = check(&d, &graph(PKGS, EDGES), DAY).unwrap();
    assert_eq!(got, ["RUSTSEC-2026-9999: unlisted_ignore not in fid_xtask::deny_scope::EXCEPTIONS"]);

    // D-057 explicitly rejects adding chrono (RUSTSEC-2026-0543) as an unlisted ignore.
    let chrono_ignore = deny("2027-03-01").strip_suffix("]\n").unwrap().to_string()
        + &entry("RUSTSEC-2026-0543", "chrono", "2027-03-01")
        + "]\n";
    let got = check(&chrono_ignore, &graph(PKGS, EDGES), DAY).unwrap();
    assert_eq!(got, ["RUSTSEC-2026-0543: unlisted_ignore not in fid_xtask::deny_scope::EXCEPTIONS"]);
}

#[test]
fn reasons_must_be_complete() {
    let base = format!("{HEAD}ignore = [\n");
    let bare = format!("{base}\"RUSTSEC-2026-0192\"]\n");
    assert_eq!(check(&bare, &graph(PKGS, EDGES), DAY).unwrap(), ["RUSTSEC-2026-0192: bad_reason missing"]);

    let vague_multi = format!("{base}{{ id = \"RUSTSEC-2026-0192\", reason = \"egui stuff\" }}]\n");
    assert_eq!(
        check(&vague_multi, &graph(PKGS, EDGES), DAY).unwrap(),
        [
            "RUSTSEC-2026-0192: bad_reason does not name epaint",
            "RUSTSEC-2026-0192: bad_reason does not name fid-spike-gpui",
            "RUSTSEC-2026-0192: bad_reason does not name fid-spike-ui",
            "RUSTSEC-2026-0192: bad_reason does not name gpui-fast",
            "RUSTSEC-2026-0192: bad_reason does not name ttf-parser",
            "RUSTSEC-2026-0192: bad_reason lacks \"only via \"",
            "RUSTSEC-2026-0192: bad_reason lacks \"unmaintained, not a vulnerability\"",
            "RUSTSEC-2026-0192: bad_reason needs exactly one \"expires YYYY-MM-DD\"",
        ]
    );

    let vague_single = format!("{base}{{ id = \"RUSTSEC-2026-0370\", reason = \"egui stuff\" }}]\n");
    assert_eq!(
        check(&vague_single, &graph(PKGS, EDGES), DAY).unwrap(),
        [
            "RUSTSEC-2026-0370: bad_reason does not name accesskit_unix",
            "RUSTSEC-2026-0370: bad_reason does not name zvariant",
            "RUSTSEC-2026-0370: bad_reason lacks \"only via fid-spike-ui\"",
            "RUSTSEC-2026-0370: bad_reason lacks \"unmaintained, not a vulnerability\"",
            "RUSTSEC-2026-0370: bad_reason needs exactly one \"expires YYYY-MM-DD\"",
        ]
    );

    let two = format!(
        "{base}{{ id = \"RUSTSEC-2026-0192\", reason = \"ttf-parser: only via fid-spike-ui (epaint) or fid-spike-gpui (gpui-fast); unmaintained, not a vulnerability; expires 2027-01-01, expires 2027-02-01\" }}]\n"
    );
    assert_eq!(
        check(&two, &graph(PKGS, EDGES), DAY).unwrap(),
        ["RUSTSEC-2026-0192: bad_reason needs exactly one \"expires YYYY-MM-DD\""]
    );
}

#[test]
fn crate_gone_from_graph_is_a_stale_ignore() {
    let pkgs: Vec<(&str, &str)> = PKGS.iter().copied().filter(|(n, _)| *n != "ttf-parser").collect();
    let edges: Vec<(&str, &str, &str)> = EDGES.iter().copied().filter(|(_, t, _)| *t != "ttf-parser").collect();
    let got = check(&deny("2027-03-01"), &graph(&pkgs, &edges), DAY).unwrap();
    assert_eq!(got, ["ttf-parser: stale_ignore RUSTSEC-2026-0192 names a crate no longer in the graph"]);
}

#[test]
fn malformed_deny_toml_is_an_error() {
    let dup = "[advisories]\nignore = [\"RUSTSEC-2026-0192\", \"RUSTSEC-2026-0192\"]\n";
    assert!(parse_ignores(dup).unwrap_err().contains("duplicate"));
    assert!(parse_ignores("[advisories]\nignore = [1]\n").is_err());
    assert!(parse_ignores("[advisories]\nignore = [{ reason = \"x\" }]\n").is_err());
    assert!(parse_ignores("[advisories\n").is_err());
}

#[test]
fn allowed_roots_are_the_spikes() {
    assert_eq!(ALLOWED_ROOTS, ["fid-spike-ui", "fid-spike-gpui"]);
    for ex in EXCEPTIONS {
        for &(root, _) in ex.scopes {
            assert!(ALLOWED_ROOTS.contains(&root), "{} root {root} not in ALLOWED_ROOTS", ex.id);
        }
    }
    for &root in ALLOWED_ROOTS {
        assert!(
            EXCEPTIONS.iter().any(|ex| ex.scopes.iter().any(|&(r, _)| r == root)),
            "ALLOWED_ROOTS entry {root} unused in EXCEPTIONS"
        );
    }
}

#[test]
fn dates() {
    assert_eq!(Date::from_unix_days(0), Date { y: 1970, m: 1, d: 1 });
    assert_eq!(Date::from_unix_days(19_782), Date { y: 2024, m: 2, d: 29 });
    assert_eq!(Date::from_unix_days(20_000), Date { y: 2024, m: 10, d: 4 });
    assert_eq!(Date::from_unix_days(-1), Date { y: 1969, m: 12, d: 31 });
    assert_eq!(Date::parse("2027-03-01"), Some(LATEST_EXPIRY));
    assert_eq!(Date::parse("2028-02-29"), Some(Date { y: 2028, m: 2, d: 29 }));
    for bad in ["2027-02-29", "2027-13-01", "2027-00-10", "2027-04-31", "2027-3-01", "2027/03/01", "+027-03-01"] {
        assert_eq!(Date::parse(bad), None, "{bad}");
    }
    assert!(Date { y: 2027, m: 3, d: 2 } > LATEST_EXPIRY);
    assert_eq!(LATEST_EXPIRY.to_string(), "2027-03-01");
}

#[test]
fn earlier_date_override_cannot_keep_an_expired_exception_alive() {
    let system = Date { y: 2027, m: 3, d: 2 };
    let earlier = Some(Date { y: 2026, m: 1, d: 1 });
    assert_eq!(effective_today(system, earlier), system);
    let got = check(&deny("2027-03-01"), &graph(PKGS, EDGES), effective_today(system, earlier)).unwrap();
    assert_eq!(got.len(), EXCEPTIONS.len(), "{got:?}");
    assert!(got.iter().all(|f| f.contains(": expired on 2027-03-01 (today 2027-03-02)")), "{got:?}");
    // A later override does move the date forward.
    assert_eq!(effective_today(DAY, Some(Date { y: 2030, m: 1, d: 1 })), Date { y: 2030, m: 1, d: 1 });
    assert_eq!(effective_today(DAY, None), DAY);
}

#[test]
fn other_relaxations_beside_the_ignores_fail() {
    let ok = deny("2027-03-01");
    let g = graph(PKGS, EDGES);
    assert_eq!(check(&ok, &g, DAY).unwrap(), Vec::<String>::new());
    let beside = " is not allowed beside the D-044 exceptions";
    let cases = [
        ("[advisories]\n", "[advisories]\nunmaintained = \"workspace\"\n", format!("advisories.unmaintained{beside}")),
        ("[advisories]\n", "[advisories]\nunsound = \"workspace\"\n", format!("advisories.unsound{beside}")),
        ("[graph]\n", "[graph]\nexclude = [\"fid-cli\"]\n", format!("graph.exclude{beside}")),
        ("[graph]\n", "[graph]\nexclude-dev = true\n", format!("graph.exclude-dev{beside}")),
        ("[graph]\n", "[graph]\ntargets = [\"x86_64-pc-windows-msvc\"]\n", format!("graph.targets{beside}")),
        ("yanked = \"deny\"", "yanked = \"warn\"", "advisories.yanked must be \"deny\"".to_string()),
        ("all-features = true", "all-features = false", "graph.all-features must be true".to_string()),
    ];
    for (from, to, want) in cases {
        let d = ok.replacen(from, to, 1);
        assert_ne!(d, ok, "{to}");
        assert_eq!(check(&d, &g, DAY).unwrap(), [format!("deny.toml: relaxed_config {want}")], "{to}");
    }
}

#[test]
fn spike_paths_must_go_through_the_granted_crate() {
    let mut edges = EDGES.to_vec();
    edges.push(("egui-winit", "zbus", "normal"));
    edges.push(("fid-spike-ui", "ttf-parser", "dev"));
    let got = check(&deny("2027-03-01"), &graph(PKGS, &edges), DAY).unwrap();
    assert_eq!(
        got,
        [
            "RUSTSEC-2026-0192: bypass_path fid-spike-ui -> ttf-parser (must go through epaint)",
            "RUSTSEC-2026-0370: bypass_path fid-spike-ui -> egui-winit -> zbus -> zvariant (must go through accesskit_unix)",
            "RUSTSEC-2026-0371: bypass_path fid-spike-ui -> egui-winit -> zbus -> zbus_names (must go through accesskit_unix)",
            "RUSTSEC-2026-0372: bypass_path fid-spike-ui -> egui-winit -> zbus -> zvariant -> zvariant_derive (must go through accesskit_unix)",
        ]
    );
}

// ---- D-057 Stage 2 / Stage 3 GPUI spike lifecycle tests ----

const STAGE2_MEMBERS: &[&str] = &["fid-spike-ui", "fid-spike-gpui", "fid-hal-idl", "fid-cli"];

fn stage2_pkgs() -> Vec<(&'static str, &'static str)> {
    let mut pkgs = PKGS.to_vec();
    pkgs.extend([("fid-spike-gpui", "0.0.1"), ("gpui-fast", "0.1.20"), ("accesskit", "0.24.1"), ("jiff", "1.1.0")]);
    pkgs
}

fn stage2_edges() -> Vec<(&'static str, &'static str, &'static str)> {
    let mut edges = EDGES.to_vec();
    edges.extend([
        ("fid-spike-gpui", "fid-hal-idl", "normal"),
        ("fid-spike-gpui", "gpui-fast", "normal"),
        ("gpui-fast", "ttf-parser", "normal"),
        ("gpui-fast", "accesskit", "normal"),
        ("gpui-fast", "jiff", "normal"),
    ]);
    edges
}

#[test]
fn stage2_gpui_spike_via_gpui_fast_passes() {
    let g = graph_with(&stage2_pkgs(), STAGE2_MEMBERS, &stage2_edges());
    assert_eq!(check(&deny("2027-03-01"), &g, DAY).unwrap(), Vec::<String>::new());
    assert_eq!(check(&deny("2027-03-01"), &g, LATEST_EXPIRY).unwrap(), Vec::<String>::new());
}

#[test]
fn stage2_gpui_spike_direct_ttf_parser_fails_bypass_path() {
    let mut edges = stage2_edges();
    edges.push(("fid-spike-gpui", "ttf-parser", "normal"));
    let g = graph_with(&stage2_pkgs(), STAGE2_MEMBERS, &edges);
    assert_eq!(
        check(&deny("2027-03-01"), &g, DAY).unwrap(),
        ["RUSTSEC-2026-0192: bypass_path fid-spike-gpui -> ttf-parser (must go through gpui-fast)"]
    );

    // Transitive bypass through a crate other than gpui-fast also fails.
    let mut pkgs = stage2_pkgs();
    pkgs.push(("ab_glyph", "0.2.29"));
    let mut edges = stage2_edges();
    edges.push(("fid-spike-gpui", "ab_glyph", "dev"));
    edges.push(("ab_glyph", "ttf-parser", "normal"));
    let g = graph_with(&pkgs, STAGE2_MEMBERS, &edges);
    assert_eq!(
        check(&deny("2027-03-01"), &g, DAY).unwrap(),
        ["RUSTSEC-2026-0192: bypass_path fid-spike-gpui -> ab_glyph -> ttf-parser (must go through gpui-fast)"]
    );
}

#[test]
fn stage2_gpui_spike_reaching_zbus_fails_escaped_scope() {
    let mut pkgs = stage2_pkgs();
    pkgs.push(("oo7", "0.6.0"));
    let mut edges = stage2_edges();
    edges.push(("fid-spike-gpui", "oo7", "normal"));
    edges.push(("oo7", "zbus", "normal"));
    let g = graph_with(&pkgs, STAGE2_MEMBERS, &edges);
    assert_eq!(
        check(&deny("2027-03-01"), &g, DAY).unwrap(),
        ["fid-spike-gpui: escaped_scope fid-spike-gpui -> oo7 -> zbus -> zbus_names"]
    );

    // Every individual D-044 zbus advisory crate is forbidden from fid-spike-gpui.
    for crate_name in ["zvariant", "zbus_names", "zvariant_derive"] {
        let mut edges = stage2_edges();
        edges.push(("fid-spike-gpui", crate_name, "normal"));
        let g = graph_with(&stage2_pkgs(), STAGE2_MEMBERS, &edges);
        assert_eq!(
            check(&deny("2027-03-01"), &g, DAY).unwrap(),
            [format!("fid-spike-gpui: escaped_scope fid-spike-gpui -> {crate_name}")],
            "{crate_name}"
        );
    }
}

#[test]
fn stage2_gpui_spike_depending_on_egui_spike_fails() {
    let mut edges = stage2_edges();
    edges.push(("fid-spike-gpui", "fid-spike-ui", "normal"));
    let g = graph_with(&stage2_pkgs(), STAGE2_MEMBERS, &edges);
    assert_eq!(
        check(&deny("2027-03-01"), &g, DAY).unwrap(),
        [
            "RUSTSEC-2026-0192: bypass_path fid-spike-gpui -> fid-spike-ui -> egui -> epaint -> ttf-parser (must go through gpui-fast)",
            "fid-spike-gpui: escaped_scope fid-spike-gpui -> fid-spike-ui -> egui-winit -> accesskit_unix -> zbus -> zbus_names",
        ]
    );

    // Reverse cross-spike dependency (fid-spike-ui -> fid-spike-gpui) also fails bypass_path.
    let mut edges = stage2_edges();
    edges.push(("fid-spike-ui", "fid-spike-gpui", "dev"));
    let g = graph_with(&stage2_pkgs(), STAGE2_MEMBERS, &edges);
    assert_eq!(
        check(&deny("2027-03-01"), &g, DAY).unwrap(),
        ["RUSTSEC-2026-0192: bypass_path fid-spike-ui -> fid-spike-gpui -> gpui-fast -> ttf-parser (must go through epaint)"]
    );
}

#[test]
fn stage2_product_crate_depending_on_gpui_spike_fails() {
    for kind in ["normal", "dev"] {
        let mut edges = stage2_edges();
        edges.push(("fid-cli", "fid-spike-gpui", kind));
        let g = graph_with(&stage2_pkgs(), STAGE2_MEMBERS, &edges);
        assert_eq!(
            check(&deny("2027-03-01"), &g, DAY).unwrap(),
            ["fid-cli: escaped_scope fid-cli -> fid-spike-gpui -> gpui-fast -> ttf-parser"],
            "edge kind {kind}"
        );
    }
}

#[test]
fn stage3_after_egui_retirement_only_gpui_ttf_parser_passes() {
    const STAGE3_EXCEPTIONS: &[Exception] = &[Exception {
        id: "RUSTSEC-2026-0192",
        crates: &["ttf-parser"],
        scopes: &[("fid-spike-gpui", "gpui-fast")],
        ends_on_egui_upgrade: false,
    }];

    // Stage 3 Option 5A: fid-spike-ui stays as a 1-dep pure-Rust archive crate; zero egui/zbus.
    let pkgs: &[(&str, &str)] = &[
        ("fid-spike-ui", "0.0.1"),
        ("fid-spike-gpui", "0.0.1"),
        ("fid-hal-idl", "0.0.1"),
        ("fid-cli", "0.0.1"),
        ("gpui-fast", "0.1.20"),
        ("accesskit", "0.24.1"),
        ("jiff", "1.1.0"),
        ("ttf-parser", "0.25.1"),
    ];
    let edges: &[(&str, &str, &str)] = &[
        ("fid-spike-ui", "fid-hal-idl", "normal"),
        ("fid-spike-gpui", "fid-hal-idl", "normal"),
        ("fid-spike-gpui", "gpui-fast", "normal"),
        ("fid-cli", "fid-hal-idl", "normal"),
        ("gpui-fast", "ttf-parser", "normal"),
        ("gpui-fast", "accesskit", "normal"),
        ("gpui-fast", "jiff", "normal"),
    ];
    let stage3_deny = deny_for(STAGE3_EXCEPTIONS, "2027-03-01");
    let g = graph_with(pkgs, STAGE2_MEMBERS, edges);
    assert_eq!(check_with(&stage3_deny, &g, DAY, STAGE3_EXCEPTIONS).unwrap(), Vec::<String>::new());

    // ends_on_egui_upgrade: false prevents false positives if egui 0.34 appears unrelatedly.
    let mut pkgs_with_egui34 = pkgs.to_vec();
    pkgs_with_egui34.push(("egui", "0.34.0"));
    let g_egui34 = graph_with(&pkgs_with_egui34, STAGE2_MEMBERS, edges);
    assert_eq!(check_with(&stage3_deny, &g_egui34, DAY, STAGE3_EXCEPTIONS).unwrap(), Vec::<String>::new());

    // After egui retirement, fid-spike-ui is no longer allowed to reach ttf-parser.
    let mut leaked_edges = edges.to_vec();
    leaked_edges.push(("fid-spike-ui", "ttf-parser", "normal"));
    let g_leaked = graph_with(pkgs, STAGE2_MEMBERS, &leaked_edges);
    assert_eq!(
        check_with(&stage3_deny, &g_leaked, DAY, STAGE3_EXCEPTIONS).unwrap(),
        ["fid-spike-ui: escaped_scope fid-spike-ui -> ttf-parser"]
    );

    // Dropping ttf-parser from gpui-fast triggers stale_ignore so 0192 can be removed too.
    let pkgs_no_ttf: Vec<(&str, &str)> = pkgs.iter().copied().filter(|(n, _)| *n != "ttf-parser").collect();
    let edges_no_ttf: Vec<(&str, &str, &str)> = edges.iter().copied().filter(|(_, t, _)| *t != "ttf-parser").collect();
    let g_no_ttf = graph_with(&pkgs_no_ttf, STAGE2_MEMBERS, &edges_no_ttf);
    assert_eq!(
        check_with(&stage3_deny, &g_no_ttf, DAY, STAGE3_EXCEPTIONS).unwrap(),
        ["ttf-parser: stale_ignore RUSTSEC-2026-0192 names a crate no longer in the graph"]
    );

    // Stage 3 single-root bad_reason enforces "only via fid-spike-gpui" AND "gpui-fast".
    let missing_root = format!(
        "{HEAD}ignore = [\n    {{ id = \"RUSTSEC-2026-0192\", reason = \"ttf-parser: only via fid-spike-ui -> gpui-fast; unmaintained, not a vulnerability; expires 2027-03-01\" }},\n]\n"
    );
    assert_eq!(
        check_with(&missing_root, &g, DAY, STAGE3_EXCEPTIONS).unwrap(),
        ["RUSTSEC-2026-0192: bad_reason lacks \"only via fid-spike-gpui\""]
    );
    let missing_via = format!(
        "{HEAD}ignore = [\n    {{ id = \"RUSTSEC-2026-0192\", reason = \"ttf-parser: only via fid-spike-gpui; unmaintained, not a vulnerability; expires 2027-03-01\" }},\n]\n"
    );
    assert_eq!(
        check_with(&missing_via, &g, DAY, STAGE3_EXCEPTIONS).unwrap(),
        ["RUSTSEC-2026-0192: bad_reason does not name gpui-fast"]
    );

    // Retired zbus ignores or chrono cannot linger in Stage 3 deny.toml.
    let stale_zbus = stage3_deny.strip_suffix("]\n").unwrap().to_string()
        + &entry("RUSTSEC-2026-0370", "zvariant", "2027-03-01")
        + "]\n";
    assert_eq!(
        check_with(&stale_zbus, &g, DAY, STAGE3_EXCEPTIONS).unwrap(),
        ["RUSTSEC-2026-0370: unlisted_ignore not in fid_xtask::deny_scope::EXCEPTIONS"]
    );
}

#[test]
fn multi_root_reason_must_name_all_allowed_roots_and_vias() {
    let g = graph_with(&stage2_pkgs(), STAGE2_MEMBERS, &stage2_edges());
    let make_0192 =
        |reason: &str| format!("{HEAD}ignore = [\n    {{ id = \"RUSTSEC-2026-0192\", reason = \"{reason}\" }},\n]\n");

    let cases = [
        (
            "ttf-parser: only via fid-spike-ui (epaint) or gpui-fast; unmaintained, not a vulnerability; expires 2027-03-01",
            "RUSTSEC-2026-0192: bad_reason does not name fid-spike-gpui",
        ),
        (
            "ttf-parser: only via fid-spike-ui (epaint) or fid-spike-gpui; unmaintained, not a vulnerability; expires 2027-03-01",
            "RUSTSEC-2026-0192: bad_reason does not name gpui-fast",
        ),
        (
            "ttf-parser: only via epaint or fid-spike-gpui (gpui-fast); unmaintained, not a vulnerability; expires 2027-03-01",
            "RUSTSEC-2026-0192: bad_reason does not name fid-spike-ui",
        ),
        (
            "ttf-parser: only via fid-spike-ui or fid-spike-gpui (gpui-fast); unmaintained, not a vulnerability; expires 2027-03-01",
            "RUSTSEC-2026-0192: bad_reason does not name epaint",
        ),
        (
            "ttf-parser: fid-spike-ui (epaint) or fid-spike-gpui (gpui-fast); unmaintained, not a vulnerability; expires 2027-03-01",
            "RUSTSEC-2026-0192: bad_reason lacks \"only via \"",
        ),
        // Substring spoofs with extra crate-identifier characters must fail closed.
        (
            "ttf-parser: only via fid-spike-ui (epaint) or fid-spike-gpui-extra (gpui-fast); unmaintained, not a vulnerability; expires 2027-03-01",
            "RUSTSEC-2026-0192: bad_reason does not name fid-spike-gpui",
        ),
        (
            "ttf-parser: only via fid-spike-ui (epaint) or fid-spike-gpui (gpui-fast-fork); unmaintained, not a vulnerability; expires 2027-03-01",
            "RUSTSEC-2026-0192: bad_reason does not name gpui-fast",
        ),
    ];
    for (reason, want) in cases {
        assert_eq!(check(&make_0192(reason), &g, DAY).unwrap(), [want], "{reason}");
    }

    // Single-root token boundary: "zvariant_derive" cannot satisfy the "zvariant" crate check.
    let spoof_zvariant = format!(
        "{HEAD}ignore = [\n    {{ id = \"RUSTSEC-2026-0370\", reason = \"zvariant_derive: only via fid-spike-ui -> accesskit_unix; unmaintained, not a vulnerability; expires 2027-03-01\" }},\n]\n"
    );
    assert_eq!(check(&spoof_zvariant, &g, DAY).unwrap(), ["RUSTSEC-2026-0370: bad_reason does not name zvariant"]);

    // Empty scopes in a custom Exception fail closed on both bad_reason and escaped_scope.
    const EMPTY_SCOPE: &[Exception] =
        &[Exception { id: "RUSTSEC-2026-0192", crates: &["ttf-parser"], scopes: &[], ends_on_egui_upgrade: false }];
    let valid_text = make_0192(
        "ttf-parser: only via fid-spike-ui (epaint) or fid-spike-gpui (gpui-fast); unmaintained, not a vulnerability; expires 2027-03-01",
    );
    let got = check_with(&valid_text, &g, DAY, EMPTY_SCOPE).unwrap();
    assert_eq!(
        got,
        [
            "RUSTSEC-2026-0192: bad_reason exception has no allowed scopes",
            "fid-spike-gpui: escaped_scope fid-spike-gpui -> gpui-fast -> ttf-parser",
            "fid-spike-ui: escaped_scope fid-spike-ui -> egui -> epaint -> ttf-parser",
        ]
    );

    // Duplicate IDs in a custom Exception table fail closed as an error.
    const DUP_EXC: &[Exception] = &[EXCEPTIONS[0], EXCEPTIONS[0]];
    assert!(check_with(&valid_text, &g, DAY, DUP_EXC).unwrap_err().contains("duplicate"));
}
