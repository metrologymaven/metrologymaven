//! AC-10 of spec node AUTO.SURF.COMPOSE: the reads of what is built into the program, without a
//! project and with one. Expected values come from the files in the repository or are labelled by
//! hand.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_compose::Composition;
use fid_store::OpenMode;
use fid_surface::{Envelope, ErrorCode, Outcome};
use std::collections::BTreeSet;

const READS: [&str; 10] = [
    "accept.check_fixes@1",
    "import.score_fidelity@1",
    "migrate.check_source@1",
    "migrate.list_sources@1",
    "registry.describe_command@1",
    "registry.diff_manifests@1",
    "registry.list_commands@1",
    "registry.show_manifest@1",
    "unc.list_contributor@1",
    "unc.show_contributor@1",
];

fn json(text: &str) -> CValue {
    parse(text.as_bytes()).unwrap()
}

fn at<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    o.get(key).unwrap_or_else(|| panic!("no {key}"))
}

fn text<'a>(v: &'a CValue, key: &str) -> &'a str {
    let CValue::Str(s) = at(v, key) else { panic!("{key} is no text") };
    s
}

fn rows<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    let CValue::Arr(rows) = at(v, key) else { panic!("{key} is no list") };
    rows
}

fn ids(v: &CValue, key: &str) -> Vec<String> {
    rows(v, key).iter().map(|r| text(r, "id").to_string()).collect()
}

/// What `command` answers to a port of `kind` with no project open.
fn ask(kind: PortKind, command: &str, params: &str) -> Envelope {
    send(&mut tracker(host(plain_host(), kind, Roots::default()).into_transport()), command, json(params))
}

fn computed(envelope: Envelope) -> CValue {
    assert_eq!(envelope.outcome, Outcome::Computed, "{envelope:?}");
    assert_eq!(envelope.journal_entry_hash, None);
    envelope.result.unwrap()
}

fn error_of(envelope: Envelope) -> (ErrorCode, String) {
    assert_eq!(envelope.outcome, Outcome::Failed, "{envelope:?}");
    let error = envelope.error.unwrap();
    (error.code, error.message)
}

#[test]
fn ac10_these_and_no_others_run_without_a_project() {
    let free: Vec<String> = Composition::workspace().unwrap().wired_free().unwrap().into_iter().collect();
    assert_eq!(free, READS);
}

#[test]
fn ac10_the_registry_lists_what_the_caller_may_know() {
    let comp = Composition::workspace().unwrap();
    let all = computed(ask(PortKind::Cli, "registry.list_commands@1", r#"{"include_hidden":true}"#));
    let listed: BTreeSet<String> = rows(&all, "commands")
        .iter()
        .map(|c| match at(c, "major") {
            CValue::Num(major) => format!("{}@{major}", text(c, "id")),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(listed, comp.majors());

    // D-035: to an agent, a command that is `never` on MCP does not exist.
    let secret = "sign.set_profile";
    assert!(listed.contains(&format!("{secret}@1")));
    let known =
        ids(&computed(ask(PortKind::Mcp, "registry.list_commands@1", r#"{"include_hidden":true}"#)), "commands");
    assert!(known.len() > 50 && known.len() < listed.len(), "{}", known.len());
    assert!(!known.iter().any(|id| id == secret));
    let describe = |kind, id: &str| ask(kind, "registry.describe_command@1", &format!(r#"{{"id":"{id}"}}"#));
    let definition = computed(describe(PortKind::Cli, secret));
    assert_eq!(text(at(&definition, "definition"), "id"), secret);
    let (code, message) = error_of(describe(PortKind::Mcp, secret));
    assert_eq!(code, ErrorCode::NotFound);
    assert!(!message.contains(secret), "{message}");
    // A misspelt name gets the names next to it.
    let (code, message) = error_of(describe(PortKind::Cli, "project.create_prt"));
    assert_eq!(code, ErrorCode::NotFound);
    assert!(message.contains("project.create_part"), "{message}");

    let r = computed(ask(PortKind::Cli, "registry.list_commands@1", r#"{"domain":"unc","side_effect":"R0"}"#));
    assert!(ids(&r, "commands").contains(&"unc.list_contributor".to_string()));
    assert!(ids(&r, "commands").iter().all(|id| id.starts_with("unc.")));
}

#[test]
fn ac10_the_manifest_shown_is_that_of_the_bus() {
    let of_bus = Composition::workspace().unwrap().manifests().registry;
    let shown = computed(ask(PortKind::Cli, "registry.show_manifest@1", r#"{"full":true}"#));
    assert_eq!(text(&shown, "digest"), of_bus.to_string());
    assert!(text(&shown, "bytes").contains("sign.set_profile"));
    let agent = computed(ask(PortKind::Mcp, "registry.show_manifest@1", r#"{"full":true}"#));
    assert_eq!(text(&agent, "view"), "agent");
    assert_ne!(text(&agent, "digest"), of_bus.to_string());
    assert!(!text(&agent, "bytes").contains("sign.set_profile"));
    // What is wrong is the manifest handed in, not the shape of the parameters.
    for (params, reason) in [(r#"{"check":"{}"}"#, "bad_artifact"), (r#"{"full":1}"#, "schema")] {
        let refusal = ask(PortKind::Cli, "registry.show_manifest@1", params);
        let details = refusal.error.clone().unwrap().details.unwrap();
        assert_eq!(text(&details, "bus_reason"), reason, "{refusal:?}");
        assert_eq!(error_of(refusal).0, ErrorCode::ValidationError);
    }
}

/// Every file of `crates/fid-unc/contributors/` is in the library.
#[test]
fn ac10_the_contributors_are_the_shipped_files() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fid-unc/contributors");
    let mut files: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|f| text(&parse(&std::fs::read(f.unwrap().path()).unwrap()).unwrap(), "id").to_string())
        .collect();
    files.sort();
    let all = computed(ask(PortKind::Cli, "unc.list_contributor@1", "{}"));
    assert_eq!(ids(&all, "contributors"), files);
    let none = computed(ask(PortKind::Cli, "unc.list_contributor@1", r#"{"applicability":"no-such-tag"}"#));
    assert!(rows(&none, "contributors").is_empty());

    let one = computed(ask(PortKind::Cli, "unc.show_contributor@1", &format!(r#"{{"id":"{}"}}"#, files[0])));
    assert_eq!(text(&one, "digest"), text(&rows(&all, "contributors")[0], "digest"));
    // The digest is that of the document without its member `digest`.
    let CValue::Obj(mut body) = json(text(&one, "canonical")) else { panic!("no object") };
    assert_eq!(body.remove("digest"), Some(CValue::Str(text(&one, "digest").to_string())));
    let body = to_canonical_bytes(&CValue::Obj(body)).unwrap();
    assert_eq!(text(&one, "digest"), digest_bytes(&body).to_string());
    let (code, message) = error_of(ask(PortKind::Cli, "unc.show_contributor@1", r#"{"id":"uc:no_such@1.0.0"}"#));
    assert_eq!(code, ErrorCode::NotFound);
    assert!(!message.contains("no_such@"), "{message}");
}

#[test]
fn ac10_the_migration_sources_are_the_register() {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/mig/sources.json");
    let register = parse(&std::fs::read(file).unwrap()).unwrap();
    let mut want = ids(&register, "entries");
    want.sort();
    let all = computed(ask(PortKind::Cli, "migrate.list_sources@1", "{}"));
    assert_eq!(ids(&all, "entries"), want);
    let (code, _) = error_of(ask(PortKind::Cli, "migrate.list_sources@1", r#"{"status":"nonsense"}"#));
    assert_eq!(code, ErrorCode::ValidationError);
}

#[test]
fn migration_probe_uses_the_hosts_import_roots_and_compares_content_with_extension() {
    let command = "migrate.check_source@1";
    let base = temp_dir("migration");
    let csv = include_bytes!("../../../fixtures/mig/src/gate/points.csv");
    std::fs::write(base.join("points.csv"), csv).unwrap();
    std::fs::write(base.join("points.qif"), csv).unwrap();
    std::fs::write(base.join("unknown.csv"), b"not a point file").unwrap();
    let params = r#"{"file":"root:qa/points.csv"}"#;
    // Probe the shipped register. A detection signature is never itself an admission.
    let direct = computed(ask(PortKind::Cli, command, r#"{"format":"csv-points"}"#));
    assert_eq!(text(&direct, "format"), "csv-points");
    for kind in [PortKind::Cli, PortKind::Mcp] {
        let mut transport = tracker(host(plain_host(), kind, roots("qa", "import", &base)).into_transport());
        assert_eq!(computed(send(&mut transport, command, json(params))), direct);
        for name in ["points.qif", "unknown.csv", "../points.csv", "absent.csv", "points.exe"] {
            let reply = send(&mut transport, command, obj(&[("file", CValue::Str(format!("root:qa/{name}")))]));
            assert_eq!(reply.outcome, Outcome::Failed, "{name}: {reply:?}");
        }
        let raw = CValue::Str(base.join("points.csv").to_string_lossy().into_owned());
        assert_eq!(send(&mut transport, command, obj(&[("file", raw)])).outcome, Outcome::Failed);
    }
    for denied in [Roots::default(), roots("qa", "export", &base)] {
        let mut transport = tracker(host(plain_host(), PortKind::Cli, denied).into_transport());
        let reply = send(&mut transport, command, json(params));
        assert_eq!(detail(&reply, "bus_reason").as_deref(), Some("bad_root"), "{reply:?}");
    }
}

/// AC-3, AC-5 and AC-6 of CORE.REG.QRY on the host: two manifests by handle, what an agent may know of
/// them, and no file that is no manifest or lies elsewhere.
#[test]
fn two_manifests_are_compared_by_handle() {
    let command = "registry.diff_manifests@1";
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join("fixtures/core/reg");
    let expected = |name: &str| parse(&std::fs::read(fixtures.join("qry").join(name)).unwrap()).unwrap();
    let ask = |kind, folder: &str, a: &str, b: &str| {
        let mut t = tracker(host(plain_host(), kind, roots("m", "import", &fixtures.join(folder))).into_transport());
        let file = |name: &str| CValue::Str(if name.starts_with('/') { name.into() } else { format!("root:m/{name}") });
        send(&mut t, command, obj(&[("a", file(a)), ("b", file(b))]))
    };
    let both = |kind| computed(ask(kind, "manifest", "v1.json", "v2.json"));
    assert_eq!(both(PortKind::Cli), expected("v1_v2.changes.json"));
    let audience = expected("audience.changes.json");
    for (kind, who) in [(PortKind::Cli, "person"), (PortKind::Mcp, "agent")] {
        let got = computed(ask(kind, "qry", "audience_a.manifest.json", "audience_b.manifest.json"));
        assert_eq!(&got, at(&audience, who));
    }
    let raw = fixtures.join("manifest/v1.json").to_string_lossy().into_owned();
    for kind in [PortKind::Cli, PortKind::Mcp] {
        for (a, code) in [
            ("tampered.json", ErrorCode::ValidationError),
            ("order.digest", ErrorCode::PolicyRefused),
            ("absent.json", ErrorCode::PreconditionFailed),
            ("../qry/cases.json", ErrorCode::RootEscape),
            (raw.as_str(), ErrorCode::RawPathRefused),
        ] {
            assert_eq!(error_of(ask(kind, "manifest", a, "v2.json")).0, code, "{a}");
        }
    }
}

/// With a project open the answers are the same, and the project is not touched.
#[test]
fn ac10_the_same_with_a_project() {
    let base = temp_dir("reads");
    let dir = new_project(&base);
    let contributors = computed(ask(PortKind::Cli, "unc.list_contributor@1", "{}"));
    let contributor = format!(r#"{{"id":"{}"}}"#, ids(&contributors, "contributors")[0]);
    // The approved-file success path for scoring is also exercised through the CLI
    // and project bus in quality_io.rs. Here a missing source must fail the same way.
    let asked = READS.map(|command| match command {
        "migrate.check_source@1" => (command, r#"{"format":"csv-points"}"#),
        "registry.describe_command@1" => (command, r#"{"id":"project.create_part"}"#),
        "unc.show_contributor@1" => (command, contributor.as_str()),
        _ => (command, "{}"),
    });
    for (command, params) in asked.into_iter().chain([("unc.show_contributor@1", r#"{"id":"uc:no_such@1.0.0"}"#)]) {
        let mut open = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
        open.open_project(fid_compose::ProjectRef::Handle("root:work/p".to_string()), OpenMode::Read).unwrap();
        let with = send(&mut tracker(open.into_transport()), command, json(params));
        let without = ask(PortKind::Cli, command, params);
        assert_eq!((&with.outcome, &with.result), (&without.outcome, &without.result), "{command}");
        assert_eq!(with.error.map(|e| e.message), without.error.map(|e| e.message), "{command}");
    }
    assert!(journal_headers(&dir).is_empty());
}
