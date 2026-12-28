//! D-072: `cargo deny` carries zero advisory ignores (`fid-spike-gpui`, `D-044` egui/zbus, and
//! `D-057` `ttf-parser` exceptions are retired), while `fid_xtask::deny_scope` remains fail-closed
//! against any unlisted ignore or relaxed config and keeps full rule-engine coverage via
//! `check_with`.
//!
//! `real_workspace_*` checks this repository's `deny.toml` against its resolved graph (all
//! targets, all features) and today's date; the other tests pin each rule on hand-built
//! `cargo metadata` graphs. `FID_DENY_TODAY=YYYY-MM-DD` can only move the date later than the
//! system clock (`effective_today`), never keep an expired exception alive.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::deny_scope::{
    check, check_with, effective_today, parse_ignores, present_crates, Date, Exception, ALLOWED_ROOTS, EXCEPTIONS,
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
    assert!(findings.is_empty(), "deny.toml invariants (D-072) no longer hold:\n{}", findings.join("\n"));

    // D-072: neither the retired GPUI spike nor unofficial GPUI forks / ttf-parser may appear in
    // the live resolved workspace graph (all targets, all features).
    let forbidden: Vec<&str> = present_crates(&g)
        .into_iter()
        .filter(|name| {
            *name == "fid-spike-gpui"
                || *name == "ttf-parser"
                || *name == "gpui-fast"
                || name.starts_with("gpui-fast-")
                || *name == "gpui-pre"
                || name.starts_with("gpui-pre-")
        })
        .collect();
    assert!(forbidden.is_empty(), "retired D-072 crates reappeared in live cargo metadata: {forbidden:?}");

    // Adding retired RUSTSEC-2026-0192 back to the live deny.toml must fail closed as unlisted_ignore.
    let with_retired = deny.replacen(
        "ignore = []",
        "ignore = [\n    { id = \"RUSTSEC-2026-0192\", reason = \"ttf-parser: only via fid-spike-gpui -> gpui-fast; unmaintained, not a vulnerability; expires 2027-03-01\" },\n]",
        1,
    );
    assert_ne!(with_retired, deny, "deny.toml must contain ignore = []");
    assert_eq!(
        check(&with_retired, &g, today()).unwrap(),
        ["RUSTSEC-2026-0192: unlisted_ignore not in fid_xtask::deny_scope::EXCEPTIONS"]
    );
}

#[test]
fn real_deny_toml_ignores_exactly_the_listed_advisories() {
    let deny = std::fs::read_to_string(root().join("deny.toml")).unwrap();
    let ignores = parse_ignores(&deny).unwrap();
    let ids: Vec<String> = ignores.iter().map(|i| i.id.clone()).collect();
    let want: Vec<String> = EXCEPTIONS.iter().map(|ex| ex.id.to_string()).collect();
    assert!(ids.is_empty(), "D-072 requires zero cargo-deny advisory ignores, found {ids:?}");
    assert!(ALLOWED_ROOTS.is_empty(), "D-072 requires empty ALLOWED_ROOTS, found {ALLOWED_ROOTS:?}");
    assert!(EXCEPTIONS.is_empty(), "D-072 requires empty EXCEPTIONS, found {EXCEPTIONS:?}");
    assert_eq!(ids, want);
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
    ("fid-spike-gpui", "0.0.1"),
    ("fid-hal-idl", "0.0.1"),
    ("fid-cli", "0.0.1"),
    ("gpui-fast", "0.1.20"),
    ("accesskit", "0.24.1"),
    ("jiff", "1.1.0"),
    ("ttf-parser", "0.25.1"),
];
const MEMBERS: &[&str] = &["fid-spike-ui", "fid-spike-gpui", "fid-hal-idl", "fid-cli"];
const EDGES: &[(&str, &str, &str)] = &[
    ("fid-spike-ui", "fid-hal-idl", "normal"),
    ("fid-spike-gpui", "fid-hal-idl", "normal"),
    ("fid-spike-gpui", "gpui-fast", "normal"),
    ("fid-cli", "fid-hal-idl", "normal"),
    ("gpui-fast", "ttf-parser", "normal"),
    ("gpui-fast", "accesskit", "normal"),
    ("gpui-fast", "jiff", "normal"),
];

fn entry(id: &str, crate_name: &str, expires: &str) -> String {
    format!(
        "    {{ id = \"{id}\", reason = \"{crate_name}: only via fid-spike-gpui -> gpui-fast; unmaintained, not a vulnerability. D-057: expires {expires}.\" }},\n"
    )
}

fn entry_for(ex: &Exception, expires: &str) -> String {
    let crate_name = ex.crates[0];
    let paths: Vec<String> = ex.scopes.iter().map(|(root, via)| format!("{root} -> {via}")).collect();
    format!(
        "    {{ id = \"{}\", reason = \"{crate_name}: only via {}; unmaintained, not a vulnerability. D-057: expires {expires}.\" }},\n",
        ex.id,
        paths.join(" or "),
    )
}

/// Synthetic single-exception table pinning the scoped-exception rule engine via `check_with`
/// now that live `EXCEPTIONS` is empty under D-072.
const SAMPLE_EXCEPTIONS: &[Exception] = &[Exception {
    id: "RUSTSEC-2026-0192",
    crates: &["ttf-parser"],
    scopes: &[("fid-spike-gpui", "gpui-fast")],
    ends_on_egui_upgrade: false,
}];

/// The non-ignore part of a compliant deny.toml.
const HEAD: &str = "[graph]\nall-features = true\n\n[advisories]\nversion = 2\nyanked = \"deny\"\n";

fn deny_empty() -> String {
    format!("{HEAD}ignore = []\n")
}

fn deny(expires: &str) -> String {
    deny_for(SAMPLE_EXCEPTIONS, expires)
}

fn deny_for(exceptions: &[Exception], expires: &str) -> String {
    let mut s = format!("{HEAD}ignore = [\n");
    for ex in exceptions {
        s += &entry_for(ex, expires);
    }
    s + "]\n"
}

fn check_sample(deny_toml: &str, g: &Graph, today: Date) -> Result<Vec<String>, String> {
    check_with(deny_toml, g, today, SAMPLE_EXCEPTIONS)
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
    assert_eq!(check(&deny_empty(), &graph(PKGS, EDGES), DAY).unwrap(), Vec::<String>::new());
    assert_eq!(check_sample(&deny("2027-03-01"), &graph(PKGS, EDGES), DAY).unwrap(), Vec::<String>::new());
    // The last valid day is still fine.
    assert_eq!(check_sample(&deny("2027-03-01"), &graph(PKGS, EDGES), LATEST_EXPIRY).unwrap(), Vec::<String>::new());
}

#[test]
fn another_workspace_crate_reaching_an_advisory_crate_fails() {
    let mut edges = EDGES.to_vec();
    edges.push(("fid-hal-idl", "ttf-parser", "normal"));
    let got = check_sample(&deny("2027-03-01"), &graph(PKGS, &edges), DAY).unwrap();
    assert_eq!(
        got,
        [
            "RUSTSEC-2026-0192: bypass_path fid-spike-gpui -> fid-hal-idl -> ttf-parser (must go through gpui-fast)",
            "fid-cli: escaped_scope fid-cli -> fid-hal-idl -> ttf-parser",
            "fid-hal-idl: escaped_scope fid-hal-idl -> ttf-parser",
            "fid-spike-ui: escaped_scope fid-spike-ui -> fid-hal-idl -> ttf-parser",
        ]
    );
}

#[test]
fn dev_and_build_edges_count() {
    let mut edges = EDGES.to_vec();
    edges.push(("fid-cli", "gpui-fast", "dev"));
    let got = check_sample(&deny("2027-03-01"), &graph(PKGS, &edges), DAY).unwrap();
    assert_eq!(got, ["fid-cli: escaped_scope fid-cli -> gpui-fast -> ttf-parser"]);

    let mut edges = EDGES.to_vec();
    edges.push(("fid-cli", "ttf-parser", "build"));
    let got = check_sample(&deny("2027-03-01"), &graph(PKGS, &edges), DAY).unwrap();
    assert_eq!(got, ["fid-cli: escaped_scope fid-cli -> ttf-parser"]);

    let mut edges = EDGES.to_vec();
    edges.push(("fid-spike-ui", "ttf-parser", "dev"));
    let got = check_sample(&deny("2027-03-01"), &graph(PKGS, &edges), DAY).unwrap();
    assert_eq!(got, ["fid-spike-ui: escaped_scope fid-spike-ui -> ttf-parser"]);
}

#[test]
fn depending_on_the_spike_itself_fails() {
    for kind in ["normal", "dev", "build"] {
        let mut edges = EDGES.to_vec();
        edges.push(("fid-cli", "fid-spike-gpui", kind));
        let got = check_sample(&deny("2027-03-01"), &graph(PKGS, &edges), DAY).unwrap();
        assert_eq!(
            got,
            ["fid-cli: escaped_scope fid-cli -> fid-spike-gpui -> gpui-fast -> ttf-parser"],
            "fid-cli edge kind {kind}"
        );
    }

    for kind in ["normal", "dev"] {
        let mut edges = EDGES.to_vec();
        edges.push(("fid-spike-ui", "fid-spike-gpui", kind));
        let got = check_sample(&deny("2027-03-01"), &graph(PKGS, &edges), DAY).unwrap();
        assert_eq!(
            got,
            ["fid-spike-ui: escaped_scope fid-spike-ui -> fid-spike-gpui -> gpui-fast -> ttf-parser"],
            "fid-spike-ui edge kind {kind}"
        );
    }
}

#[test]
fn passed_expiry_fails() {
    let after = Date { y: 2027, m: 3, d: 2 };
    let got = check_sample(&deny("2027-03-01"), &graph(PKGS, EDGES), after).unwrap();
    let want: Vec<String> =
        SAMPLE_EXCEPTIONS.iter().map(|ex| format!("{}: expired on 2027-03-01 (today 2027-03-02)", ex.id)).collect();
    assert_eq!(got, ["RUSTSEC-2026-0192: expired on 2027-03-01 (today 2027-03-02)"]);
    assert_eq!(got, want);
}

#[test]
fn expiry_past_the_limit_fails() {
    let got = check_sample(&deny("2027-03-02"), &graph(PKGS, EDGES), DAY).unwrap();
    let want: Vec<String> = SAMPLE_EXCEPTIONS
        .iter()
        .map(|ex| format!("{}: expired date 2027-03-02 is past the D-044 limit 2027-03-01", ex.id))
        .collect();
    assert_eq!(got, ["RUSTSEC-2026-0192: expired date 2027-03-02 is past the D-044 limit 2027-03-01"]);
    assert_eq!(got, want);
}

#[test]
fn egui_034_rule_respects_ends_on_egui_upgrade_flag() {
    let mut pkgs = PKGS.to_vec();
    pkgs.push(("egui", "0.34.0"));
    let g = graph(&pkgs, EDGES);

    // An exception with `ends_on_egui_upgrade: false` has no false positive on egui >= 0.34.
    assert_eq!(check_sample(&deny("2027-03-01"), &g, DAY).unwrap(), Vec::<String>::new());

    // Exceptions opting into `ends_on_egui_upgrade: true` still fail closed on egui >= 0.34.
    const EGUI_GATED: &[Exception] = &[Exception {
        id: "RUSTSEC-2026-0192",
        crates: &["ttf-parser"],
        scopes: &[("fid-spike-gpui", "gpui-fast")],
        ends_on_egui_upgrade: true,
    }];
    assert_eq!(
        check_with(&deny_for(EGUI_GATED, "2027-03-01"), &g, DAY, EGUI_GATED).unwrap(),
        ["RUSTSEC-2026-0192: egui_upgraded egui >= 0.34 is in the graph"]
    );
}

#[test]
fn unlisted_ignore_fails() {
    // Under D-072 (live EXCEPTIONS = &[]), EVERY advisory ignore fails closed as unlisted_ignore,
    // including retired D-057 ttf-parser (RUSTSEC-2026-0192), chrono, and retired D-044 zbus.
    let live_cases = [
        ("RUSTSEC-2026-0192", "ttf-parser"),
        ("RUSTSEC-2026-9999", "wgpu"),
        ("RUSTSEC-2026-0543", "chrono"),
        ("RUSTSEC-2026-0370", "zvariant"),
        ("RUSTSEC-2026-0371", "zbus_names"),
        ("RUSTSEC-2026-0372", "zvariant_derive"),
    ];
    for (id, crate_name) in live_cases {
        let d = format!("{HEAD}ignore = [\n{}]\n", entry(id, crate_name, "2027-03-01"));
        let got = check(&d, &graph(PKGS, EDGES), DAY).unwrap();
        assert_eq!(got, [format!("{id}: unlisted_ignore not in fid_xtask::deny_scope::EXCEPTIONS")], "live {id}");
    }

    // With a non-empty synthetic exception table, any additional unlisted ignore also fails closed.
    for (id, crate_name) in &live_cases[1..] {
        let d =
            deny("2027-03-01").strip_suffix("]\n").unwrap().to_string() + &entry(id, crate_name, "2027-03-01") + "]\n";
        let got = check_sample(&d, &graph(PKGS, EDGES), DAY).unwrap();
        assert_eq!(got, [format!("{id}: unlisted_ignore not in fid_xtask::deny_scope::EXCEPTIONS")], "sample {id}");
    }
}

#[test]
fn reasons_must_be_complete() {
    let base = format!("{HEAD}ignore = [\n");
    let g = graph(PKGS, EDGES);

    let bare = format!("{base}\"RUSTSEC-2026-0192\"]\n");
    assert_eq!(check_sample(&bare, &g, DAY).unwrap(), ["RUSTSEC-2026-0192: bad_reason missing"]);

    let vague = format!("{base}{{ id = \"RUSTSEC-2026-0192\", reason = \"gpui stuff\" }}]\n");
    assert_eq!(
        check_sample(&vague, &g, DAY).unwrap(),
        [
            "RUSTSEC-2026-0192: bad_reason does not name gpui-fast",
            "RUSTSEC-2026-0192: bad_reason does not name ttf-parser",
            "RUSTSEC-2026-0192: bad_reason lacks \"only via fid-spike-gpui\"",
            "RUSTSEC-2026-0192: bad_reason lacks \"unmaintained, not a vulnerability\"",
            "RUSTSEC-2026-0192: bad_reason needs exactly one \"expires YYYY-MM-DD\"",
        ]
    );

    let two = format!(
        "{base}{{ id = \"RUSTSEC-2026-0192\", reason = \"ttf-parser: only via fid-spike-gpui -> gpui-fast; unmaintained, not a vulnerability; expires 2027-01-01, expires 2027-02-01\" }}]\n"
    );
    assert_eq!(
        check_sample(&two, &g, DAY).unwrap(),
        ["RUSTSEC-2026-0192: bad_reason needs exactly one \"expires YYYY-MM-DD\""]
    );

    // Stale dual-root reason must fail closed against a single-root exception.
    let stale_stage2 = format!(
        "{base}{{ id = \"RUSTSEC-2026-0192\", reason = \"ttf-parser 0.25: only via fid-spike-ui -> egui 0.33 (epaint) or fid-spike-gpui -> gpui-fast 0.1.20; unmaintained, not a vulnerability; expires 2027-03-01\" }}]\n"
    );
    assert_eq!(
        check_sample(&stale_stage2, &g, DAY).unwrap(),
        ["RUSTSEC-2026-0192: bad_reason lacks \"only via fid-spike-gpui\""]
    );

    let wrong_root = format!(
        "{base}{{ id = \"RUSTSEC-2026-0192\", reason = \"ttf-parser: only via fid-spike-ui -> gpui-fast; unmaintained, not a vulnerability; expires 2027-03-01\" }}]\n"
    );
    assert_eq!(
        check_sample(&wrong_root, &g, DAY).unwrap(),
        ["RUSTSEC-2026-0192: bad_reason lacks \"only via fid-spike-gpui\""]
    );

    let missing_via = format!(
        "{base}{{ id = \"RUSTSEC-2026-0192\", reason = \"ttf-parser: only via fid-spike-gpui; unmaintained, not a vulnerability; expires 2027-03-01\" }}]\n"
    );
    assert_eq!(check_sample(&missing_via, &g, DAY).unwrap(), ["RUSTSEC-2026-0192: bad_reason does not name gpui-fast"]);
}

#[test]
fn crate_gone_from_graph_is_a_stale_ignore() {
    let pkgs: Vec<(&str, &str)> = PKGS.iter().copied().filter(|(n, _)| *n != "ttf-parser").collect();
    let edges: Vec<(&str, &str, &str)> = EDGES.iter().copied().filter(|(_, t, _)| *t != "ttf-parser").collect();
    let got = check_sample(&deny("2027-03-01"), &graph(&pkgs, &edges), DAY).unwrap();
    assert_eq!(got, ["ttf-parser: stale_ignore RUSTSEC-2026-0192 names a crate no longer in the graph"]);
}

#[test]
fn malformed_deny_toml_is_an_error() {
    let dup = "[advisories]\nignore = [\"RUSTSEC-2026-0192\", \"RUSTSEC-2026-0192\"]\n";
    assert!(parse_ignores(dup).unwrap_err().contains("duplicate"));
    assert!(parse_ignores("[advisories]\nignore = [1]\n").is_err());
    assert!(parse_ignores("[advisories]\nignore = [{ reason = \"x\" }]\n").is_err());
    assert!(parse_ignores("[advisories\n").is_err());
    assert!(parse_ignores("[advisories]\nignore = []\n").unwrap().is_empty());
}

#[test]
fn allowed_roots_and_exceptions_are_empty_under_d072() {
    assert!(ALLOWED_ROOTS.is_empty());
    assert!(EXCEPTIONS.is_empty());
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
    let got = check_sample(&deny("2027-03-01"), &graph(PKGS, EDGES), effective_today(system, earlier)).unwrap();
    assert_eq!(got.len(), SAMPLE_EXCEPTIONS.len(), "{got:?}");
    assert!(got.iter().all(|f| f.contains(": expired on 2027-03-01 (today 2027-03-02)")), "{got:?}");
    // A later override does move the date forward.
    assert_eq!(effective_today(DAY, Some(Date { y: 2030, m: 1, d: 1 })), Date { y: 2030, m: 1, d: 1 });
    assert_eq!(effective_today(DAY, None), DAY);
}

#[test]
fn other_relaxations_beside_the_ignores_fail() {
    let ok_empty = deny_empty();
    let ok_sample = deny("2027-03-01");
    let g = graph(PKGS, EDGES);
    assert_eq!(check(&ok_empty, &g, DAY).unwrap(), Vec::<String>::new());
    assert_eq!(check_sample(&ok_sample, &g, DAY).unwrap(), Vec::<String>::new());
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
        let d_empty = ok_empty.replacen(from, to, 1);
        assert_ne!(d_empty, ok_empty, "{to}");
        assert_eq!(check(&d_empty, &g, DAY).unwrap(), [format!("deny.toml: relaxed_config {want}")], "empty {to}");

        let d_sample = ok_sample.replacen(from, to, 1);
        assert_ne!(d_sample, ok_sample, "{to}");
        assert_eq!(
            check_sample(&d_sample, &g, DAY).unwrap(),
            [format!("deny.toml: relaxed_config {want}")],
            "sample {to}"
        );
    }
}

#[test]
fn gpui_spike_direct_and_transitive_ttf_parser_fails_bypass_path() {
    for kind in ["normal", "dev"] {
        let mut edges = EDGES.to_vec();
        edges.push(("fid-spike-gpui", "ttf-parser", kind));
        assert_eq!(
            check_sample(&deny("2027-03-01"), &graph(PKGS, &edges), DAY).unwrap(),
            ["RUSTSEC-2026-0192: bypass_path fid-spike-gpui -> ttf-parser (must go through gpui-fast)"],
            "edge kind {kind}"
        );
    }

    // Transitive bypass through a crate other than gpui-fast also fails.
    let mut pkgs = PKGS.to_vec();
    pkgs.push(("ab_glyph", "0.2.29"));
    let mut edges = EDGES.to_vec();
    edges.push(("fid-spike-gpui", "ab_glyph", "dev"));
    edges.push(("ab_glyph", "ttf-parser", "normal"));
    assert_eq!(
        check_sample(&deny("2027-03-01"), &graph(&pkgs, &edges), DAY).unwrap(),
        ["RUSTSEC-2026-0192: bypass_path fid-spike-gpui -> ab_glyph -> ttf-parser (must go through gpui-fast)"]
    );
}

#[test]
fn retired_egui_spike_reaching_ttf_parser_fails_escaped_scope() {
    let mut edges = EDGES.to_vec();
    edges.push(("fid-spike-ui", "ttf-parser", "normal"));
    assert_eq!(
        check_sample(&deny("2027-03-01"), &graph(PKGS, &edges), DAY).unwrap(),
        ["fid-spike-ui: escaped_scope fid-spike-ui -> ttf-parser"]
    );

    // Re-introducing egui dev-dependencies into fid-spike-ui fails escaped_scope.
    let mut pkgs = PKGS.to_vec();
    pkgs.extend([("egui", "0.33.3"), ("epaint", "0.33.3")]);
    let mut edges = EDGES.to_vec();
    edges.extend([("fid-spike-ui", "egui", "dev"), ("egui", "epaint", "normal"), ("epaint", "ttf-parser", "normal")]);
    assert_eq!(
        check_sample(&deny("2027-03-01"), &graph(&pkgs, &edges), DAY).unwrap(),
        ["fid-spike-ui: escaped_scope fid-spike-ui -> egui -> epaint -> ttf-parser"]
    );

    // Cross-spike dependency from fid-spike-gpui onto a regressed fid-spike-ui trips both rules.
    edges.push(("fid-spike-gpui", "fid-spike-ui", "normal"));
    assert_eq!(
        check_sample(&deny("2027-03-01"), &graph(&pkgs, &edges), DAY).unwrap(),
        [
            "RUSTSEC-2026-0192: bypass_path fid-spike-gpui -> fid-spike-ui -> egui -> epaint -> ttf-parser (must go through gpui-fast)",
            "fid-spike-ui: escaped_scope fid-spike-ui -> egui -> epaint -> ttf-parser",
        ]
    );
}

#[test]
fn single_root_reason_token_boundaries_reject_spoofs() {
    let g = graph(PKGS, EDGES);
    let make_0192 =
        |reason: &str| format!("{HEAD}ignore = [\n    {{ id = \"RUSTSEC-2026-0192\", reason = \"{reason}\" }},\n]\n");

    let cases = [
        (
            "owned_ttf_parser: only via fid-spike-gpui -> gpui-fast; unmaintained, not a vulnerability; expires 2027-03-01",
            "RUSTSEC-2026-0192: bad_reason does not name ttf-parser",
        ),
        (
            "ttf-parser-extra: only via fid-spike-gpui -> gpui-fast; unmaintained, not a vulnerability; expires 2027-03-01",
            "RUSTSEC-2026-0192: bad_reason does not name ttf-parser",
        ),
        (
            "ttf-parser: only via fid-spike-gpui-extra -> gpui-fast; unmaintained, not a vulnerability; expires 2027-03-01",
            "RUSTSEC-2026-0192: bad_reason lacks \"only via fid-spike-gpui\"",
        ),
        (
            "ttf-parser: only via fid-spike-gpui -> gpui-fast-fork; unmaintained, not a vulnerability; expires 2027-03-01",
            "RUSTSEC-2026-0192: bad_reason does not name gpui-fast",
        ),
    ];
    for (reason, want) in cases {
        assert_eq!(check_sample(&make_0192(reason), &g, DAY).unwrap(), [want], "{reason}");
    }
}

#[test]
fn custom_multi_exception_scope_groups_isolate_roots() {
    const MULTI: &[Exception] = &[
        Exception {
            id: "RUSTSEC-2026-0192",
            crates: &["ttf-parser"],
            scopes: &[("fid-spike-ui", "epaint"), ("fid-spike-gpui", "gpui-fast")],
            ends_on_egui_upgrade: false,
        },
        Exception {
            id: "RUSTSEC-2026-0370",
            crates: &["zvariant"],
            scopes: &[("fid-spike-ui", "accesskit_unix")],
            ends_on_egui_upgrade: false,
        },
    ];

    let mut pkgs = PKGS.to_vec();
    pkgs.extend([
        ("egui", "0.33.3"),
        ("epaint", "0.33.3"),
        ("accesskit_unix", "0.17.2"),
        ("oo7", "0.6.0"),
        ("zbus", "5.19.0"),
        ("zvariant", "5.15.1"),
    ]);
    let mut edges = EDGES.to_vec();
    edges.extend([
        ("fid-spike-ui", "egui", "dev"),
        ("egui", "epaint", "normal"),
        ("epaint", "ttf-parser", "normal"),
        ("fid-spike-ui", "accesskit_unix", "dev"),
        ("accesskit_unix", "zbus", "normal"),
        ("zbus", "zvariant", "normal"),
        ("fid-spike-gpui", "oo7", "normal"),
        ("oo7", "zbus", "normal"),
    ]);

    let g = graph_with(&pkgs, MEMBERS, &edges);
    assert_eq!(
        check_with(&deny_for(MULTI, "2027-03-01"), &g, DAY, MULTI).unwrap(),
        ["fid-spike-gpui: escaped_scope fid-spike-gpui -> oo7 -> zbus -> zvariant"]
    );
}

#[test]
fn custom_multi_root_reason_empty_tables_and_duplicates() {
    const MULTI_ROOT: &[Exception] = &[Exception {
        id: "RUSTSEC-2026-0192",
        crates: &["ttf-parser"],
        scopes: &[("fid-spike-ui", "epaint"), ("fid-spike-gpui", "gpui-fast")],
        ends_on_egui_upgrade: false,
    }];

    let mut pkgs = PKGS.to_vec();
    pkgs.extend([("egui", "0.33.3"), ("epaint", "0.33.3")]);
    let mut edges = EDGES.to_vec();
    edges.extend([("fid-spike-ui", "egui", "dev"), ("egui", "epaint", "normal"), ("epaint", "ttf-parser", "normal")]);
    let g = graph(&pkgs, &edges);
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
        assert_eq!(check_with(&make_0192(reason), &g, DAY, MULTI_ROOT).unwrap(), [want], "{reason}");
    }

    // Empty scopes in a custom Exception fail closed on both bad_reason and escaped_scope.
    const EMPTY_SCOPE: &[Exception] =
        &[Exception { id: "RUSTSEC-2026-0192", crates: &["ttf-parser"], scopes: &[], ends_on_egui_upgrade: false }];
    let valid_text = make_0192(
        "ttf-parser: only via fid-spike-gpui -> gpui-fast; unmaintained, not a vulnerability; expires 2027-03-01",
    );
    assert_eq!(
        check_with(&valid_text, &graph(PKGS, EDGES), DAY, EMPTY_SCOPE).unwrap(),
        [
            "RUSTSEC-2026-0192: bad_reason exception has no allowed scopes",
            "fid-spike-gpui: escaped_scope fid-spike-gpui -> gpui-fast -> ttf-parser",
        ]
    );

    // Empty crates in a custom Exception fail closed on bad_reason.
    const EMPTY_CRATES: &[Exception] = &[Exception {
        id: "RUSTSEC-2026-0192",
        crates: &[],
        scopes: &[("fid-spike-gpui", "gpui-fast")],
        ends_on_egui_upgrade: false,
    }];
    assert_eq!(
        check_with(&valid_text, &graph(PKGS, EDGES), DAY, EMPTY_CRATES).unwrap(),
        ["RUSTSEC-2026-0192: bad_reason exception names no crates"]
    );

    // Duplicate IDs in a custom Exception table fail closed as an error.
    const DUP_EXC: &[Exception] = &[SAMPLE_EXCEPTIONS[0], SAMPLE_EXCEPTIONS[0]];
    assert!(check_with(&valid_text, &graph(PKGS, EDGES), DAY, DUP_EXC).unwrap_err().contains("duplicate"));
}
