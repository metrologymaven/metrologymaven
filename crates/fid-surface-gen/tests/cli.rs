//! AUTO.SURF.GEN AC-1, AC-2 and AC-5 through the `fid-surface-gen` binary that `cargo xtask gen-surfaces` runs. The
//! expected tree is written by `fixtures/auto/surf/gen/make_fixtures.py` (independent
//! Python reference); `gen.rs` covers the rest.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn run(args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fid-surface-gen")).current_dir(repo_root()).args(args).output().unwrap();
    (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap())
}

fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(root, &p, out);
            } else {
                let rel = p.strip_prefix(root).unwrap();
                let key: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                out.insert(key.join("/"), fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn expected() -> BTreeMap<String, Vec<u8>> {
    let raw = fs::read(repo_root().join("fixtures/auto/surf/gen/expected-min-classes.json")).unwrap();
    let fid_canon::CValue::Obj(o) = fid_canon::parse(&raw).unwrap() else { panic!("expected an object") };
    o.into_iter()
        .map(|(k, v)| match v {
            fid_canon::CValue::Str(s) => (k, s.into_bytes()),
            other => panic!("{k}: {other:?}"),
        })
        .collect()
}

#[test]
fn gen_surfaces_twice_gives_the_reference_tree() {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("gen-surfaces");
    let _ = fs::remove_dir_all(&base);
    let mut trees = Vec::new();
    for name in ["a", "b"] {
        let out = base.join(name);
        let out_s = out.to_string_lossy().into_owned();
        let (code, stdout) =
            run(&["--manifest", "fixtures/manifest/min-classes.json", "--out", &out_s, "--test-emitter", "echo"]);
        assert_eq!(code, 0, "{stdout}");
        assert!(stdout.contains("echo: 14 files, 13 commands"), "{stdout}");
        // The registered MCP (AUTO.MCP.PROJ), docs (AUTO.SURF.DOCS), and CLI (AUTO.CLI.TREE) emitters run too.
        assert!(stdout.contains("mcp: 2 files, 10 commands"), "{stdout}");
        assert!(stdout.contains("docs: 25 files, 13 commands"), "{stdout}");
        assert!(stdout.contains("cli: 2 files, 13 commands"), "{stdout}");
        // And the completion scripts (AUTO.CLI.COMP): four scripts and the index.
        assert!(stdout.contains("completions: 5 files, 13 commands"), "{stdout}");
        // And the Skills (AUTO.MCP.SKILLS): only the index, as this manifest has no task guides.
        assert!(stdout.contains("skills: 1 files, 0 commands"), "{stdout}");
        trees.push(tree(&out));
    }
    assert_eq!(trees[0], trees[1]);
    let (echo, rest): (BTreeMap<_, _>, BTreeMap<_, _>) =
        trees[0].clone().into_iter().partition(|(k, _)| k.starts_with("echo/"));
    assert_eq!(echo, expected());
    let (mcp, rest): (BTreeMap<_, _>, BTreeMap<_, _>) = rest.into_iter().partition(|(k, _)| k.starts_with("mcp/"));
    let (docs, rest): (BTreeMap<_, _>, BTreeMap<_, _>) = rest.into_iter().partition(|(k, _)| k.starts_with("docs/"));
    let (skills, rest): (BTreeMap<_, _>, BTreeMap<_, _>) =
        rest.into_iter().partition(|(k, _)| k.starts_with("skills/"));
    let (completions, cli): (BTreeMap<_, _>, BTreeMap<_, _>) =
        rest.into_iter().partition(|(k, _)| k.starts_with("completions/"));
    // AUTO.MCP.PROJ AC-1: the MCP tool list equals the golden of `fixtures/mcp/make_fixtures.py`.
    let golden = fs::read(repo_root().join("fixtures/mcp/min-classes.tools.json")).unwrap();
    assert_eq!(mcp.get("mcp/mcp-tools.json"), Some(&golden), "mcp/mcp-tools.json differs from the golden");
    let index = String::from_utf8(mcp.get("mcp/surface-index.json").unwrap().clone()).unwrap();
    assert!(index.starts_with("{\"_header\":\"generated, do not edit; manifest sha256:"), "{index}");
    assert!(
        !index.contains("motion.move_axis")
            && !index.contains("trust.sign_record")
            && !index.contains("plugin.install_pack")
    );
    assert_eq!(mcp.len(), 2, "{:?}", mcp.keys().collect::<Vec<_>>());
    // AUTO.SURF.DOCS: docs/ surface emits 13 ref records + 10 domain indexes + classes.json + surface-index.json.
    assert_eq!(docs.len(), 25, "{:?}", docs.keys().collect::<Vec<_>>());
    assert!(docs.contains_key("docs/classes.json"));
    assert!(docs.contains_key("docs/surface-index.json"));
    // AUTO.CLI.TREE REQ-001: cli/cli-tree.json equals the golden of `fixtures/cli/make_fixtures.py`.
    let cli_golden = fs::read(repo_root().join("fixtures/cli/min-classes.tree.json")).unwrap();
    assert_eq!(cli.get("cli/cli-tree.json"), Some(&cli_golden), "cli/cli-tree.json differs from the golden");
    assert_eq!(cli.len(), 2, "{:?}", cli.keys().collect::<Vec<_>>());
    // AUTO.CLI.COMP AC-1: the scripts and index equal the `complete` surface fixture.
    assert_eq!(completions.len(), 5, "{:?}", completions.keys().collect::<Vec<_>>());
    for (path, bytes) in &completions {
        let want = fs::read(repo_root().join("fixtures/surfaces/complete").join(path)).unwrap();
        assert_eq!(bytes, &want, "{path}");
    }
    let want = fs::read(repo_root().join("fixtures/surfaces/complete/skills/surface-index.json")).unwrap();
    assert_eq!(skills, BTreeMap::from([("skills/surface-index.json".to_string(), want)]));
    for (path, bytes) in &trees[0] {
        assert!(!bytes.contains(&b'\r'), "{path} has a CR byte");
    }
}

#[test]
fn gen_surfaces_usage_errors() {
    assert_eq!(run(&[]).0, 2);
    assert_eq!(run(&["--manifest", "x", "--out", "y", "--test-emitter", "nope"]).0, 2);
    let missing = Path::new(env!("CARGO_TARGET_TMPDIR")).join("gen-surfaces-missing");
    let (code, _) = run(&["--manifest", "no/such/manifest.json", "--out", &missing.to_string_lossy()]);
    assert_eq!(code, 1);
    assert!(!missing.exists());
}
