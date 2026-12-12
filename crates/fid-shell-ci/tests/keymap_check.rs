//! Integration tests for `fid-shell-ci keymap-check` (`VIZ.SHELL.PALETTE.KEYMAP`, `REQ-001`,
//! `REQ-002`, `AC-1`, `AC-2`).

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_shell::{GuiAction, GuiActionId, GuiActionRegistry, KeyScope, MessageId};
use fid_shell_ci::keymap_check::run_keymap_check_on_file;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf()
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("keymap-check-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fid-shell-ci")
}

#[test]
fn ac1_keymap_check_cli_passes_manifest_200_and_fid_shell_src_deterministically() {
    let root = repo_root();
    let manifest = root.join("fixtures/viz/palette/manifest-200.json");
    let src_root = root.join("crates/fid-shell/src");

    let out1 = Command::new(cli_bin())
        .args(["keymap-check", "--manifest"])
        .arg(&manifest)
        .args(["--src-root"])
        .arg(&src_root)
        .arg("--json")
        .output()
        .expect("run keymap-check #1");
    assert_eq!(
        out1.status.code(),
        Some(0),
        "AC-1 must exit 0; stdout={} stderr={}",
        String::from_utf8_lossy(&out1.stdout),
        String::from_utf8_lossy(&out1.stderr)
    );

    let out2 = Command::new(cli_bin())
        .args(["keymap-check", "--manifest"])
        .arg(&manifest)
        .args(["--src-root"])
        .arg(&src_root)
        .arg("--json")
        .output()
        .expect("run keymap-check #2");
    assert_eq!(out2.status.code(), Some(0));
    assert_eq!(out1.stdout, out2.stdout, "canonical JSON output must be byte-identical across runs");

    let CValue::Obj(map) = parse(&out1.stdout).expect("parse JSON output") else {
        panic!("expected JSON object");
    };
    assert_eq!(map.get("format"), Some(&CValue::Str("fid.keymap.check".to_string())));
    assert_eq!(map.get("passed"), Some(&CValue::Bool(true)));
    assert_eq!(map.get("commands_checked"), Some(&CValue::Num(161.0)));
    assert_eq!(map.get("gui_actions_checked"), Some(&CValue::Num(31.0)));
    assert_eq!(map.get("findings"), Some(&CValue::Arr(Vec::new())));
    let Some(CValue::Num(scanned)) = map.get("files_scanned") else {
        panic!("expected files_scanned number");
    };
    assert!(*scanned >= 12.0, "expected >= 12 scanned Rust files, got {scanned}");
}

#[test]
fn ac2_unreachable_gui_action_fails_naming_action_and_cli_exits_1_on_unreachable_command() {
    let manifest = repo_root().join("fixtures/viz/palette/manifest-200.json");

    // 1. AC-2 exact scenario: test GUI action with palette: false and no binding -> fails naming it.
    let mut reg = GuiActionRegistry::built_in_shell();
    reg.register(GuiAction {
        id: GuiActionId::parse("shell.test.missing_binding").unwrap(),
        title: MessageId::parse("action.shell.palette.open").unwrap(),
        scope: KeyScope::Global,
        palette: false,
        default_key: None,
        menu: None,
    })
    .unwrap();
    let audit = run_keymap_check_on_file(&manifest, None, None, Some(&reg)).expect("run audit");
    assert!(!audit.passed, "AC-2 must fail on unreachable GUI action");
    assert!(audit
        .findings
        .iter()
        .any(|f| f.rule == "unreachable-gui-action" && f.action == "shell.test.missing_binding"));
    assert!(audit.format_human().contains("shell.test.missing_binding"));

    // 2. CLI exit 1 when a GUI-visible manifest command declares x-ui.palette = false and no shortcut.
    let tmp = TempDirGuard::new("unreachable-cmd");
    let raw = fs::read(&manifest).unwrap();
    let CValue::Obj(mut m_root) = parse(&raw).unwrap() else {
        panic!("manifest root");
    };
    let Some(CValue::Arr(cmds)) = m_root.get_mut("commands") else {
        panic!("manifest commands");
    };
    // Pick the first GUI-visible active command without a shortcut and set x-ui.palette = false,
    // recomputing its definition_digest so fid_surface::project accepts the canonical manifest!
    let mut target_id = String::new();
    for c in cmds.iter_mut() {
        let CValue::Obj(obj) = c else {
            continue;
        };
        let is_gui =
            matches!(obj.get("exposure"), Some(CValue::Arr(arr)) if arr.contains(&CValue::Str("gui".to_string())));
        let is_active = matches!(obj.get("lifecycle"), Some(CValue::Obj(lc)) if lc.get("state") == Some(&CValue::Str("active".to_string())));
        let has_shortcut = matches!(
            obj.get("params_schema"),
            Some(CValue::Obj(ps)) if matches!(ps.get("x-ui"), Some(CValue::Obj(xui)) if xui.contains_key("shortcut"))
        );
        if is_gui && is_active && !has_shortcut {
            if let (Some(CValue::Str(id)), Some(CValue::Num(maj))) = (obj.get("id"), obj.get("major")) {
                target_id = format!("{id}@{}", *maj as u32);
            }
            if let Some(CValue::Obj(ps)) = obj.get_mut("params_schema") {
                let xui_val = ps.entry("x-ui".to_string()).or_insert_with(|| CValue::Obj(BTreeMap::new()));
                if let CValue::Obj(xui) = xui_val {
                    xui.insert("palette".to_string(), CValue::Bool(false));
                }
            }
            // Recompute definition_digest (canonical bytes of command object without definition_digest).
            obj.remove("definition_digest");
            let canon_cmd = to_canonical_bytes(&CValue::Obj(obj.clone())).unwrap();
            let dig = fid_canon::digest_bytes(&canon_cmd);
            obj.insert("definition_digest".to_string(), CValue::Str(dig.to_string()));
            break;
        }
    }
    assert!(!target_id.is_empty(), "expected at least one GUI-visible active command without shortcut");

    let mutated_bytes = to_canonical_bytes(&CValue::Obj(m_root)).unwrap();
    let bad_manifest = tmp.path().join("unreachable-manifest.json");
    fs::write(&bad_manifest, &mutated_bytes).unwrap();

    let out = Command::new(cli_bin())
        .args(["keymap-check", "--manifest"])
        .arg(&bad_manifest)
        .arg("--json")
        .output()
        .expect("run keymap-check on unreachable manifest");
    assert_eq!(
        out.status.code(),
        Some(1),
        "unreachable manifest command must exit 1; stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains(&target_id), "CLI output must name offending command {target_id}: {stdout}");
    assert!(stdout.contains("unreachable-command"));
}

#[test]
fn req001_keymap_check_cli_exits_1_on_handauthored_menu_in_src_root() {
    let manifest = repo_root().join("fixtures/viz/palette/manifest-200.json");
    let tmp = TempDirGuard::new("handauthored-menu");
    let src_dir = tmp.path().join("src");
    fs::create_dir_all(&src_dir).unwrap();
    let bad_file = src_dir.join("bad_menu.rs");
    fs::write(
        &bad_file,
        r#"
fn build_sneaky_menu(host: &mut DockHost) {
    let entry = MenuEntry { id: "file.open".into(), title, command };
    host.set_menu_bar(vec![entry]);
}
"#,
    )
    .unwrap();

    let out = Command::new(cli_bin())
        .args(["keymap-check", "--manifest"])
        .arg(&manifest)
        .args(["--src-root"])
        .arg(&src_dir)
        .arg("--json")
        .output()
        .expect("run keymap-check on bad src-root");
    assert_eq!(out.status.code(), Some(1), "hand-authored menu must exit 1");

    let CValue::Obj(map) = parse(&out.stdout).expect("parse JSON") else {
        panic!("expected JSON object");
    };
    assert_eq!(map.get("passed"), Some(&CValue::Bool(false)));
    let Some(CValue::Arr(findings)) = map.get("findings") else {
        panic!("expected findings array");
    };
    assert_eq!(findings.len(), 2, "expected MenuEntry literal and set_menu_bar findings, got {findings:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("hand-authored-menu"));
    assert!(stdout.contains("bad_menu.rs"));
}

#[test]
fn keymap_check_cli_exits_2_on_bad_args_missing_file_corrupt_manifest_and_symlink() {
    let tmp = TempDirGuard::new("errors");

    // 1. Missing --manifest -> exit 2.
    let no_arg = Command::new(cli_bin()).args(["keymap-check"]).output().expect("no arg");
    assert_eq!(no_arg.status.code(), Some(2));

    // 2. Missing file -> exit 2.
    let missing = Command::new(cli_bin())
        .args(["keymap-check", "--manifest"])
        .arg(tmp.path().join("missing.json"))
        .output()
        .expect("missing");
    assert_eq!(missing.status.code(), Some(2));

    // 3. Corrupt manifest -> exit 2.
    let corrupt = tmp.path().join("corrupt.json");
    fs::write(&corrupt, b"{ \"format\": 1 }").unwrap();
    let corrupt_out =
        Command::new(cli_bin()).args(["keymap-check", "--manifest"]).arg(&corrupt).output().expect("corrupt");
    assert_eq!(corrupt_out.status.code(), Some(2));

    // 4. Symlink manifest and symlink inside --src-root -> exit 2.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let real_manifest = repo_root().join("fixtures/viz/palette/manifest-200.json");
        let link_manifest = tmp.path().join("link-manifest.json");
        symlink(&real_manifest, &link_manifest).unwrap();
        let sym_out = Command::new(cli_bin())
            .args(["keymap-check", "--manifest"])
            .arg(&link_manifest)
            .output()
            .expect("symlink manifest");
        assert_eq!(sym_out.status.code(), Some(2), "symlink manifest must be refused with exit 2");

        let src_dir = tmp.path().join("src_sym");
        fs::create_dir_all(&src_dir).unwrap();
        let real_rs = tmp.path().join("target.rs");
        fs::write(&real_rs, "pub fn ok() {}\n").unwrap();
        symlink(&real_rs, src_dir.join("linked.rs")).unwrap();
        let sym_src_out = Command::new(cli_bin())
            .args(["keymap-check", "--manifest"])
            .arg(&real_manifest)
            .args(["--src-root"])
            .arg(&src_dir)
            .output()
            .expect("symlink src file");
        assert_eq!(sym_src_out.status.code(), Some(2), "symlink in --src-root must be refused with exit 2");
    }
}

#[test]
fn wave2_keymap_check_cli_and_scanner_close_probes_1_to_3_and_all_new_bypasses() {
    use fid_shell_ci::keymap_check::scan_source_for_handauthored_menus;

    let manifest = repo_root().join("fixtures/viz/palette/manifest-200.json");
    let tmp = TempDirGuard::new("wave2-probes");

    // Reviewer Probe 1: #[cfg(test)] struct field immediately before hand-authored menu -> EXIT 1 (3 findings).
    let p1 = tmp.path().join("p1");
    fs::create_dir_all(&p1).unwrap();
    fs::write(
        p1.join("a.rs"),
        "pub struct S { #[cfg(test)] pub f: bool, pub x: bool }\npub fn bad(h: &mut DockHost) { let e = MenuEntry { id: \"\".into(), title, command }; h.set_menu_bar(vec![e]); let _ = AxNodeSpec::new(\"a\", AxRole::MenuItem, n); }\n",
    )
    .unwrap();
    let out1 = Command::new(cli_bin())
        .args(["keymap-check", "--manifest"])
        .arg(&manifest)
        .args(["--src-root"])
        .arg(&p1)
        .arg("--json")
        .output()
        .expect("run probe 1");
    assert_eq!(out1.status.code(), Some(1), "Probe 1 must exit 1: {}", String::from_utf8_lossy(&out1.stdout));
    let CValue::Obj(m1) = parse(&out1.stdout).unwrap() else {
        panic!("probe 1 json");
    };
    let Some(CValue::Arr(f1)) = m1.get("findings") else {
        panic!("probe 1 findings");
    };
    assert_eq!(f1.len(), 3, "Probe 1 must report all 3 findings, got {f1:?}");

    // Reviewer Probe 2: non-ASCII UTF-8 char after #[cfg(test)] -> EXIT 0 (no panic!).
    let p2 = tmp.path().join("p2");
    fs::create_dir_all(&p2).unwrap();
    fs::write(
        p2.join("b.rs"),
        "#[cfg(test)] \u{2022}\n#[cfg(test)] \u{1F680}\n#[cfg(test)] \u{00B1}\n#[cfg(test)] \u{2014}\n",
    )
    .unwrap();
    let out2 = Command::new(cli_bin())
        .args(["keymap-check", "--manifest"])
        .arg(&manifest)
        .args(["--src-root"])
        .arg(&p2)
        .arg("--json")
        .output()
        .expect("run probe 2");
    assert_eq!(
        out2.status.code(),
        Some(0),
        "Probe 2 must exit 0 without panicking; stderr={}",
        String::from_utf8_lossy(&out2.stderr)
    );

    // Reviewer Probe 3: UFCS ::set_menu_bar + grouped AxRole::{Menu, MenuItem} -> EXIT 1.
    let p3 = tmp.path().join("p3");
    fs::create_dir_all(&p3).unwrap();
    fs::write(
        p3.join("c.rs"),
        "use crate::a11y::AxRole::{Menu, MenuItem};\npub fn bad(h: &mut DockHost) { DockHost::set_menu_bar(h, vec![]); }\n",
    )
    .unwrap();
    let out3 = Command::new(cli_bin())
        .args(["keymap-check", "--manifest"])
        .arg(&manifest)
        .args(["--src-root"])
        .arg(&p3)
        .arg("--json")
        .output()
        .expect("run probe 3");
    assert_eq!(out3.status.code(), Some(1), "Probe 3 must exit 1: {}", String::from_utf8_lossy(&out3.stdout));
    let CValue::Obj(m3) = parse(&out3.stdout).unwrap() else {
        panic!("probe 3 json");
    };
    let Some(CValue::Arr(f3)) = m3.get("findings") else {
        panic!("probe 3 findings");
    };
    assert_eq!(f3.len(), 2, "Probe 3 must catch both AxRole::{{Menu, MenuItem}} and ::set_menu_bar, got {f3:?}");

    // Library unit assertions for Challenger NEW #4, NEW #8, and Reviewer Minor #6a.
    assert!(scan_source_for_handauthored_menus(
        "#[cfg(all(test, unix))] fn t(h: &mut DockHost) { h.set_menu_bar(vec![]); }\n",
        "custom/test_only.rs"
    )
    .is_empty());
    assert_eq!(
        scan_source_for_handauthored_menus(
            "#[cfg(not(test))] fn p(h: &mut DockHost) { h.set_menu_bar(vec![]); }\n",
            "custom/prod.rs"
        )
        .len(),
        1
    );
    assert_eq!(
        scan_source_for_handauthored_menus(
            "fn m(x: i32, h: &mut DockHost) -> i32 { match x { #[cfg(test)] 0 => 1, _ => { let e = MenuEntry { id: \"x\".into() }; h.set_menu_bar(vec![e]); 2 } } }\n",
            "custom/arm.rs"
        )
        .len(),
        2
    );
    assert_eq!(
        scan_source_for_handauthored_menus(
            "use crate::dock::MenuEntry as ME;\ntype M = MenuEntry;\nuse crate::a11y::AxRole as R;\nuse crate::a11y::AxRole::*;\nfn f(h: &mut DockHost) {\n    let p = DockHost::set_menu_bar;\n    h.r#set_menu_bar(vec![]);\n    let _ = AxRole::r#MenuItem;\n    mk_menu!(MenuEntry);\n}\n",
            "custom/bypasses.rs"
        )
        .len(),
        8
    );
    assert_eq!(
        scan_source_for_handauthored_menus(
            "fn f(h: &mut DockHost) { let e = MenuEntry { id: \"x\".into() }; h.set_menu_bar(vec![e]); let _ = AxRole::MenuItem; }\n",
            "other_crate/src/palette/keymap.rs"
        )
        .len(),
        3
    );
    assert!(scan_source_for_handauthored_menus(
        "impl std::fmt::Display for MenuEntry { fn fmt(&self, _f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Ok(()) } }\n",
        "custom/impl_for.rs"
    )
    .is_empty());
}
