//! End-to-end automated acceptance tests for `VIZ.SHELL.DOCK.HOST` (`AC-1`..`AC-6`) +
//! out-of-process `fid-northstar audit-ui --require-matrix --json` & falsifiability check.

#![cfg(not(target_family = "wasm"))]
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{BusError, Detail, InternalReason, ValidationReason};
use fid_bus::handler::{
    EntityId, EntityRef, Event, Handler, HandlerCtx, HandlerError, HandlerSet, SettingKey, StateView, ValidParams,
};
use fid_bus::pipeline::{AppendFailure, AppendOutcome, Bus, BusEnv, BusParts, RecordJournal};
use fid_bus::policy::projection::RequestId;
use fid_bus::port::{CallParts, LocalBus, LocalPort, SessionHost};
use fid_bus::principal::{Channel, OsUser, SessionId, UpgradeClock};
use fid_bus::route::SessionRouter;
use fid_bus::unit::Normalised;
use fid_bus::validate::{CommandTable, Compiled, Hooks, NoRoots, RefLookup};
use fid_bus_api::PortKind;
use fid_canon::{parse, CValue, Digest};
use fid_dep::{command_def as dep_command_def, show_dependencies, EdgeIndex, EdgesSet, ShowDependencies};
use fid_journal::branch::BranchName;
use fid_journal::stream::{format_utc, ActivityLog, ActivityLogConfig, Streams};
use fid_journal::verify::{verify_store, VerifyOptions};
use fid_journal::{AppendRequest, EntryHash, EntryTime, Manifests, GENESIS_PREV};
use fid_project_cmd::lifecycle::read_store_identity;
use fid_registry::manifest::export_with;
use fid_registry::{Catalogue, CommandDecl, CommandDef, ContextTypes, PredContext};
use fid_render::scene::proj::SceneGraph;
use fid_shell::export::{export_audit_matrix, MATRIX_SCALES_PCT};
use fid_shell::{
    CameraInputTarget, CameraState, ContextActionStrip, DepGraphLens, DepLensEdge, DepStage, DockArea, DockError,
    DockHost, ExternalViewportSurface, FocusModeState, HudChip, LogicalViewportSize, MessageId, PanelDecl, PanelHost,
    PanelId, PickInputTarget, RedockMode, SharedGpuContext, ShellBus, ShellError, SplitAxis, ThemeId, TokenBundle,
    ViewportCacheState, ViewportInputEvent, WindowRect, BUILD_TIME_PANELS_JSON, DEMO_PANEL_RESULTS, DEMO_PANEL_TREE,
    DEMO_PANEL_VIEWPORT,
};
use fid_store::{CopyTarget, FolderId, OpenMode, ProjectLocation, Store, StoreError, TxnError};
use fid_surface::Outcome;
use fid_types::CommandId;
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-shell-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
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

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create dest dir");
    for entry in fs::read_dir(src).expect("read src dir") {
        let entry = entry.expect("dir entry");
        let ty = entry.file_type().expect("file type");
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path);
        } else {
            fs::copy(entry.path(), dst_path).expect("copy fixture file");
        }
    }
}

struct LocalCopyTarget {
    parent: PathBuf,
    id: FolderId,
    name: String,
}

impl LocalCopyTarget {
    fn new(parent: &Path, name: &str) -> Self {
        Self { parent: parent.to_path_buf(), id: FolderId::of_path(parent).unwrap(), name: name.to_string() }
    }
}

impl CopyTarget for LocalCopyTarget {
    fn parent_path(&self) -> &Path {
        &self.parent
    }
    fn parent_id(&self) -> FolderId {
        self.id
    }
    fn target_name(&self) -> &str {
        &self.name
    }
}

fn plain_publish(publish: &dyn Fn() -> Result<(), StoreError>) -> Result<(), TxnError> {
    publish().map_err(TxnError::from)
}

fn max_mtime_in_tree(path: &Path) -> Option<SystemTime> {
    let meta = fs::metadata(path).ok()?;
    let mut best = meta.modified().ok();
    if meta.is_dir() {
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                if let Some(child_t) = max_mtime_in_tree(&entry.path()) {
                    best = Some(match best {
                        Some(cur) if cur >= child_t => cur,
                        _ => child_t,
                    });
                }
            }
        }
    }
    best
}

fn is_crate_bin_fresh(bin: &Path, root: &Path, crate_dir_name: &str) -> bool {
    let Ok(bin_mtime) = fs::metadata(bin).and_then(|m| m.modified()) else {
        return false;
    };
    let crate_dir = root.join("crates").join(crate_dir_name);
    let cargo_mtime = max_mtime_in_tree(&crate_dir.join("Cargo.toml"));
    let src_mtime = max_mtime_in_tree(&crate_dir.join("src"));
    let latest_src = match (cargo_mtime, src_mtime) {
        (Some(a), Some(b)) => a.max(b),
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => return false,
    };
    bin_mtime >= latest_src
}

fn sibling_bin_candidates(cur_exe: Option<&Path>, root: &Path, bin_stem: &str, exe_suffix: &str) -> Vec<PathBuf> {
    let bin_name = format!("{bin_stem}{exe_suffix}");
    let mut candidates = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    };

    let mut detected_profile: Option<&'static str> = None;
    if let Some(exe) = cur_exe {
        for ancestor in exe.ancestors().skip(1) {
            let Some(name) = ancestor.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name == "build" || name == "deps" {
                if let Some(profile_dir) = ancestor.parent() {
                    push_unique(profile_dir.join(&bin_name));
                    let profile_name = profile_dir.file_name().and_then(|n| n.to_str());
                    if let Some(target_base) = profile_dir.parent() {
                        match profile_name {
                            Some("release") => {
                                detected_profile = Some("release");
                                push_unique(target_base.join("debug").join(&bin_name));
                            }
                            Some("debug") => {
                                detected_profile = Some("debug");
                                push_unique(target_base.join("release").join(&bin_name));
                            }
                            _ => {
                                push_unique(target_base.join("debug").join(&bin_name));
                                push_unique(target_base.join("release").join(&bin_name));
                            }
                        }
                    }
                    break;
                }
            }
            if name == "debug" || name == "release" {
                let primary = if name == "release" { "release" } else { "debug" };
                let secondary = if primary == "release" { "debug" } else { "release" };
                detected_profile = Some(primary);
                push_unique(ancestor.join(&bin_name));
                if let Some(target_base) = ancestor.parent() {
                    push_unique(target_base.join(secondary).join(&bin_name));
                }
                break;
            }
        }
    }

    let (primary_profile, secondary_profile) = match detected_profile {
        Some("release") => ("release", "debug"),
        _ => ("debug", "release"),
    };
    let ws_target = root.join("target");
    push_unique(ws_target.join(primary_profile).join(&bin_name));
    push_unique(ws_target.join(secondary_profile).join(&bin_name));
    candidates
}

fn resolve_workspace_tool_bin(pkg: &str, bin_stem: &str, env_override: &str) -> PathBuf {
    let exe_suffix = std::env::consts::EXE_SUFFIX;
    let root = repo_root();

    if let Some(override_path) = std::env::var_os(env_override) {
        let p = PathBuf::from(override_path);
        if p.is_file() {
            return p;
        }
    }

    let cur_exe = std::env::current_exe().ok();
    for candidate in sibling_bin_candidates(cur_exe.as_deref(), &root, bin_stem, exe_suffix) {
        if candidate.is_file() && is_crate_bin_fresh(&candidate, &root, pkg) {
            return candidate;
        }
    }

    let isolated_target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{pkg}-isolated-build"));
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let run_build = |offline: bool| {
        let mut cmd = Command::new(&cargo);
        cmd.arg("build");
        if offline {
            cmd.arg("--offline");
        }
        cmd.args(["--locked", "-q", "--manifest-path"])
            .arg(root.join("Cargo.toml"))
            .args(["-p", pkg, "--bin", bin_stem, "--target-dir"])
            .arg(&isolated_target)
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("RUSTC_WRAPPER")
            .env_remove("RUSTC_WORKSPACE_WRAPPER")
            .stdin(Stdio::null());
        cmd.output().expect("spawn isolated cargo build")
    };

    let offline_out = run_build(true);
    if !offline_out.status.success() {
        let offline_stderr = String::from_utf8_lossy(&offline_out.stderr);
        let fallback_out = run_build(false);
        assert!(
            fallback_out.status.success(),
            "isolated cargo build -p {pkg} failed.\n--offline --locked:\n{offline_stderr}\n--locked:\n{}",
            String::from_utf8_lossy(&fallback_out.stderr)
        );
    }
    let built = isolated_target.join("debug").join(format!("{bin_stem}{exe_suffix}"));
    assert!(built.is_file(), "expected built binary at {}", built.display());
    built
}

fn resolve_fid_northstar_bin() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| resolve_workspace_tool_bin("fid-northstar", "fid-northstar", "FID_NORTHSTAR_BIN"))
}

fn resolve_fid_xtask_bin() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| resolve_workspace_tool_bin("fid-xtask", "fid-xtask", "FID_XTASK_BIN"))
}

// ------------------------------------------------------------------ AC-1 & AC-2

#[test]
fn ac1_split_tab_float_multi_window_redock_and_last_viewport() {
    let root = repo_root();
    let fixture_src = root.join("fixtures/projects/min.fid");
    assert!(fixture_src.is_dir(), "expected fixtures/projects/min.fid directory");
    assert!(!fixture_src.join("lock").exists(), "min.fid fixture must not contain a lock file");

    // Copy min.fid into CARGO_TARGET_TMPDIR so Store::open never writes blobs/tmp/ into the repo.
    let tmp = TempDirGuard::new("ac1-min-project");
    let project_dir = tmp.path().join("min.fid");
    copy_dir_recursive(&fixture_src, &project_dir);

    let (loc, _lock) = ProjectLocation::open(&project_dir, OpenMode::Read).expect("ProjectLocation::open on min.fid");
    assert_eq!(loc.uuid(), "01936f00-0000-7000-8000-000000000001");

    let store = Store::open(&project_dir, OpenMode::Read).expect("Store::open on copied min.fid");
    let report = verify_store(&store, "record", &VerifyOptions::default()).expect("verify_store on min.fid");
    assert!(report.ok(), "min.fid journal verification failed: {:?}", report.failure);
    assert_eq!(report.checked.entries, 2);

    let identity = read_store_identity(&store).expect("read_store_identity on min.fid");
    assert_eq!(identity.project().to_string(), "01936f00-0000-7000-8000-000000000001");
    assert_eq!(identity.namespace().to_string(), "01936f00-0000-4000-8000-000000000002");

    // Verify Store::copy_to works end-to-end (proves kernels/<64-hex> passes HexName & tmp/00 is clean).
    let copy_parent = tmp.path().join("copy-out");
    fs::create_dir_all(&copy_parent).unwrap();
    let copied_store =
        store.copy_to(&LocalCopyTarget::new(&copy_parent, "cloned.fid"), |_| Ok(()), plain_publish).expect("copy_to");
    assert_eq!(copied_store.location().root(), copy_parent.join("cloned.fid"));
    drop(copied_store);
    drop(store);

    // Multi-window shared GPU device + 3 demo panels through split -> tab -> float -> close/show -> redock.
    let policy_path = root.join("platform/gpu-policy.toml");
    let gpu_ctx = SharedGpuContext::new_headless(Some(&policy_path)).expect("SharedGpuContext::new_headless");
    let vp_primary = gpu_ctx.create_viewport();
    let vp_secondary = gpu_ctx.create_viewport();
    assert!(vp_primary.shared_context().same_device(vp_secondary.shared_context()));
    assert_eq!(vp_primary.shared_context().context_id(), vp_secondary.shared_context().context_id());

    let mut host = DockHost::from_shared_context(&gpu_ctx);
    host.register_demo_panels().expect("register 3 demo panels");

    let vp_id = PanelId::parse(DEMO_PANEL_VIEWPORT).unwrap();
    let tree_id = PanelId::parse(DEMO_PANEL_TREE).unwrap();
    let res_id = PanelId::parse(DEMO_PANEL_RESULTS).unwrap();

    host.split_panel(&vp_id, &tree_id, SplitAxis::Horizontal, 3000).expect("split viz.tree");
    host.tab_panel(&tree_id, &res_id).expect("tab viz.results onto viz.tree");

    let float_rect = WindowRect { x: 1920, y: 120, width: 800, height: 600 };
    let float_wid = host.float_panel(&res_id, 1, float_rect).expect("float viz.results onto secondary monitor");
    let floating = host.floating_windows().get(&float_wid).expect("floating window registered");
    assert_eq!(floating.monitor_index, 1);
    assert_eq!(floating.rect, float_rect);
    assert_eq!(floating.shared_gpu_context_id, gpu_ctx.context_id());

    // Closing the final open viewport MUST be refused with LastViewport while leaving state intact.
    assert_eq!(host.close(&vp_id), Err(DockError::LastViewport));
    assert!(!host.hidden_panels().contains(&vp_id));

    // Closing and re-showing a non-viewport panel keeps it registered.
    host.close(&tree_id).expect("close viz.tree");
    assert!(host.is_registered(&tree_id));
    assert!(host.hidden_panels().contains(&tree_id));
    host.show(&tree_id).expect("re-show viz.tree");
    assert!(!host.hidden_panels().contains(&tree_id));

    // Re-dock floating panel back into primary window and confirm floating window prunes.
    host.redock_panel(&res_id, &vp_id, RedockMode::Split(SplitAxis::Vertical, 7000)).expect("redock viz.results");
    assert!(host.floating_windows().is_empty());
    for id in [&vp_id, &tree_id, &res_id] {
        assert!(host.is_registered(id), "panel {id} must stay registered");
    }

    let actual_snapshot = host.snapshot_canonical_json().expect("canonical dock snapshot");
    let expected_path = root.join("fixtures/viz/dock-host/expected-ac1-snapshot.json");
    let expected_snapshot = fs::read(&expected_path).expect("read expected-ac1-snapshot.json");
    assert_eq!(
        String::from_utf8_lossy(&actual_snapshot),
        String::from_utf8_lossy(&expected_snapshot),
        "AC-1 dock tree snapshot must match fixtures/viz/dock-host/expected-ac1-snapshot.json byte-for-byte"
    );

    // Secondary viewport can be closed while primary remains, then closing last viewport fails.
    let vp2_id = PanelId::parse("viz.viewport_aux").unwrap();
    host.register(PanelDecl {
        id: vp2_id.clone(),
        owning_crate: "fid-shell".to_string(),
        title: MessageId::parse("panel.viz.viewport_aux.title").unwrap(),
        default_area: DockArea::Right,
        is_viewport: true,
        redact_in_capture: false,
        render: Box::new(|ui| ui.viewport_slot("aux", fid_shell::UntrustedText::from_content("Aux Viewport"), "ready")),
    })
    .unwrap();
    host.close(&vp2_id).expect("closing second viewport succeeds while primary remains");
    assert_eq!(host.close(&vp_id), Err(DockError::LastViewport));
}

#[test]
fn ac2_duplicate_panel_viz_tree() {
    let mut host = DockHost::new(1);
    let tree_id = PanelId::parse("viz.tree").unwrap();
    host.register(PanelDecl {
        id: tree_id.clone(),
        owning_crate: "fid-shell".to_string(),
        title: MessageId::parse("panel.viz.tree.title").unwrap(),
        default_area: DockArea::Left,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(|_| {}),
    })
    .expect("first viz.tree registration succeeds");

    let before_snapshot = host.snapshot_canonical_json().unwrap();

    let dup_err = host.register(PanelDecl {
        id: tree_id.clone(),
        owning_crate: "fid-shell".to_string(),
        title: MessageId::parse("panel.viz.tree_dup.title").unwrap(),
        default_area: DockArea::Right,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(|_| {}),
    });
    assert_eq!(dup_err, Err(DockError::DuplicatePanel(tree_id.clone())));
    assert_eq!(
        host.snapshot_canonical_json().unwrap(),
        before_snapshot,
        "host state must be unchanged after DuplicatePanel"
    );

    // UnknownPanel error paths.
    let missing = PanelId::parse("viz.missing").unwrap();
    assert_eq!(host.show(&missing), Err(DockError::UnknownPanel(missing.clone())));
    assert_eq!(host.focus(&missing), Err(DockError::UnknownPanel(missing.clone())));
    assert_eq!(host.close(&missing), Err(DockError::UnknownPanel(missing)));

    // PanelId regex boundaries (REQ-002).
    for ok in ["viz.tree", "viz.results", "a.b_1.c2"] {
        assert!(PanelId::parse(ok).is_ok(), "expected valid PanelId {ok:?}");
    }
    for bad in ["", "viz", "Viz.tree", "viz..tree", "viz.tree.", "1viz.tree", "viz.tree-bad"] {
        assert!(matches!(PanelId::parse(bad), Err(DockError::InvalidPanelId(_))), "expected invalid PanelId {bad:?}");
    }
}

// ------------------------------------------------------------------ AC-3

#[test]
fn ac3_no_side_doors_and_negative_mutation_dep_check() {
    let root = repo_root();

    // 1. Verify workspace config registers fid-shell in viewer layer and [surfaces] allowlist.
    let allowlist = fs::read_to_string(root.join("lint-allowlist.toml")).unwrap();
    let surfaces_line = allowlist
        .lines()
        .find(|l| l.starts_with(r#"crates = ["fid-cli""#))
        .expect("[surfaces] crates line with fid-cli first");
    assert!(surfaces_line.contains(r#""fid-shell""#), "lint-allowlist.toml [surfaces] must list fid-shell");

    let layers = fs::read_to_string(root.join("layers.toml")).unwrap();
    assert!(layers.contains(r#""fid-shell" = "viewer""#), "layers.toml must assign fid-shell to viewer");

    // 2. Positive out-of-process `fid-xtask lint-crate-graph` on live workspace -> exit 0.
    let xtask = resolve_fid_xtask_bin();
    let live = Command::new(xtask)
        .args(["lint-crate-graph", "--workspace"])
        .arg(&root)
        .stdin(Stdio::null())
        .output()
        .expect("run fid-xtask lint-crate-graph on live workspace");
    assert!(
        live.status.success(),
        "live workspace lint-crate-graph failed ({:?}):\nstdout:\n{}\nstderr:\n{}",
        live.status.code(),
        String::from_utf8_lossy(&live.stdout),
        String::from_utf8_lossy(&live.stderr)
    );
    assert!(String::from_utf8_lossy(&live.stdout).contains("lint-crate-graph: ok"));

    // 3. Negative control: isolated synthetic workspace where `fid-shell` adds direct engine mutation
    // dependencies on `fid-bus` and `fid-state` -> exit 1 naming `fid-shell: surface_dep` & `mutable_state`.
    let tmp = TempDirGuard::new("ac3-negative-ws");
    let ws = tmp.path();
    fs::write(
        ws.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"fid-shell\", \"fid-bus\", \"fid-state\"]\n",
    )
    .unwrap();
    for (name, deps) in [
        ("fid-state", ""),
        ("fid-bus", "fid-state = { path = \"../fid-state\" }\n"),
        ("fid-shell", "fid-bus = { path = \"../fid-bus\" }\nfid-state = { path = \"../fid-state\" }\n"),
    ] {
        let dir = ws.join(name);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.0.1\"\nedition = \"2021\"\n\n[dependencies]\n{deps}"),
        )
        .unwrap();
        fs::write(dir.join("src/lib.rs"), "").unwrap();
    }

    let neg = Command::new(xtask)
        .args(["lint-crate-graph", "--workspace"])
        .arg(ws)
        .arg("--allowlist")
        .arg(root.join("lint-allowlist.toml"))
        .stdin(Stdio::null())
        .output()
        .expect("run fid-xtask lint-crate-graph on synthetic negative workspace");
    assert_eq!(
        neg.status.code(),
        Some(1),
        "expected exit 1 on disallowed fid-shell mutation deps; got {:?}\nstdout:\n{}\nstderr:\n{}",
        neg.status.code(),
        String::from_utf8_lossy(&neg.stdout),
        String::from_utf8_lossy(&neg.stderr)
    );
    let stdout = String::from_utf8_lossy(&neg.stdout);
    assert!(stdout.contains("fid-shell: surface_dep fid-shell -> fid-bus"), "missing surface_dep finding:\n{stdout}");
    assert!(
        stdout.contains("fid-shell: mutable_state fid-shell -> fid-state"),
        "missing mutable_state finding:\n{stdout}"
    );
}

// ------------------------------------------------------------------ AC-4

struct NoSchemaHooks;

impl Hooks for NoSchemaHooks {
    fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no quantities")))
    }
    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

#[test]
fn ac4_panels_json_matches_schema_and_app_manifest() {
    let root = repo_root();
    let schema_bytes = fs::read(root.join("schemas/panels-1.json")).expect("read schemas/panels-1.json");
    let schema_val = parse(&schema_bytes).expect("parse schemas/panels-1.json");
    let compiled = Compiled::compile(&schema_val).expect("compile schemas/panels-1.json via Draft 2020-12 validator");

    let mut host = DockHost::new(1);
    host.register_demo_panels().unwrap();
    let exported_bytes = host.export_panels_json().expect("export panels.json");

    // 1. Build-time OUT_DIR/panels.json matches runtime DockHost export byte-for-byte (D0).
    assert_eq!(
        BUILD_TIME_PANELS_JSON.as_bytes(),
        exported_bytes.as_slice(),
        "build.rs OUT_DIR/panels.json must equal DockHost::export_panels_json() byte-for-byte"
    );

    // 2. Validate runtime export, build-time export, and existing fixtures/manifest/panels.json against schema + app manifest.
    let manifest_fixture_bytes = fs::read(root.join("fixtures/manifest/panels.json")).unwrap();
    for (label, bytes, expected_ids) in [
        ("runtime export_panels_json", exported_bytes.as_slice(), vec!["viz.results", "viz.tree", "viz.viewport"]),
        (
            "build.rs OUT_DIR/panels.json",
            BUILD_TIME_PANELS_JSON.as_bytes(),
            vec!["viz.results", "viz.tree", "viz.viewport"],
        ),
        (
            "fixtures/manifest/panels.json",
            manifest_fixture_bytes.as_slice(),
            vec!["report.outline", "report.preview", "view.viewport"],
        ),
    ] {
        let val = parse(bytes).expect("parse panels.json");
        if let Err(err) = compiled.evaluate(&val, &NoSchemaHooks) {
            panic!(
                "{label} failed schemas/panels-1.json validation: {} at {} ({})",
                err.keyword, err.pointer, err.message
            );
        }
        let ids = fid_app_manifest::read_id_list(bytes, "fid.panels", "panels")
            .unwrap_or_else(|e| panic!("{label} rejected by fid_app_manifest::read_id_list: {e}"));
        let want: BTreeSet<String> = expected_ids.into_iter().map(str::to_string).collect();
        assert_eq!(ids, want, "{label} panel ID set mismatch");
    }

    // 3. Negative schema checks: invalid ID, wrong version, extra key, duplicate entry.
    for (name, bad_json) in [
        (
            "bad panel id",
            r#"{"format":"fid.panels","panels":[{"crate":"fid-shell","id":"BadID","title":"panel.bad.title"}],"version":1}"#,
        ),
        ("wrong version", r#"{"format":"fid.panels","panels":[],"version":2}"#),
        ("extra top-level key", r#"{"extra":true,"format":"fid.panels","panels":[],"version":1}"#),
        (
            "duplicate panel item",
            r#"{"format":"fid.panels","panels":[{"crate":"fid-shell","id":"viz.tree","title":"panel.viz.tree.title"},{"crate":"fid-shell","id":"viz.tree","title":"panel.viz.tree.title"}],"version":1}"#,
        ),
    ] {
        let val = parse(bad_json.as_bytes()).unwrap();
        assert!(compiled.evaluate(&val, &NoSchemaHooks).is_err(), "expected schema rejection for {name}");
    }

    // 4. Menu-bar and dialog hosting surfaces (NODE.md Scope).
    host.set_menu_bar(vec![fid_shell::MenuEntry {
        id: "menu.file.open".to_string(),
        title: MessageId::parse("menu.file.open").unwrap(),
        command: CommandId::parse("project.open_project@1").unwrap(),
    }]);
    assert_eq!(host.menu_bar().len(), 1);
    host.open_dialog(fid_shell::DialogSpec {
        id: "dialog.open".to_string(),
        title: MessageId::parse("dialog.open.title").unwrap(),
        modal: true,
    });
    assert!(host.active_dialog().is_some_and(|d| d.modal));
    assert!(host.close_dialog().is_some());
    assert!(host.active_dialog().is_none());

    // 5. CLI binary `fid-shell-export panels` writes byte-identical canonical panels.json.
    let cli_tmp = TempDirGuard::new("ac4-panels-cli");
    let out_panels = cli_tmp.path().join("panels.json");
    let export_bin = env!("CARGO_BIN_EXE_fid-shell-export");
    let status = Command::new(export_bin)
        .arg("panels")
        .arg(&out_panels)
        .stdin(Stdio::null())
        .status()
        .expect("run fid-shell-export panels");
    assert!(status.success(), "fid-shell-export panels failed");
    assert_eq!(fs::read(&out_panels).unwrap(), exported_bytes);
}

// ------------------------------------------------------------------ AC-5

#[derive(Default)]
struct RecordingCamera {
    events: Vec<ViewportInputEvent>,
    orbit_count: u64,
}

impl CameraInputTarget for RecordingCamera {
    fn on_viewport_input(&mut self, event: ViewportInputEvent) -> bool {
        self.events.push(event);
        match event {
            ViewportInputEvent::Wheel { .. } | ViewportInputEvent::PointerMove { .. } => {
                self.orbit_count += 1;
                true
            }
            _ => false,
        }
    }
}

#[derive(Default)]
struct RecordingPicker {
    picks: Vec<(f64, f64)>,
}

impl PickInputTarget for RecordingPicker {
    fn on_pick_request(&mut self, x_px: f64, y_px: f64) {
        self.picks.push((x_px, y_px));
    }
}

#[test]
fn ac5_viewport_1280x720_at_150pct_and_zero_idle_3d_passes() {
    let root = repo_root();
    let bundle = TokenBundle::load_from_dir(&root.join("design/tokens")).unwrap();
    let light_palette = bundle.theme(ThemeId::Light).unwrap().viewport_palette();
    let dark_palette = bundle.theme(ThemeId::Dark).unwrap().viewport_palette();
    assert_ne!(light_palette, dark_palette);

    let logical = LogicalViewportSize { width: 1280, height: 720, scale_pct: 150 };
    let physical = logical.physical_size().unwrap();
    assert_eq!(physical, (1920, 1080));

    let policy_path = root.join("platform/gpu-policy.toml");
    let mut vp = SharedGpuContext::new_headless(Some(&policy_path)).unwrap().create_viewport();

    let mut camera = CameraState::default();
    let mut state = ViewportCacheState {
        scene_digest: fid_shell::sample_scene_digest(1),
        camera_hash: camera.hash(),
        streaming_epoch: 1,
        physical_size: physical,
    };

    // Frame 1: exact 1920x1080 physical pixels, 1 pass, 1 rebuild, 0 interactive readbacks.
    {
        let presented = vp.present(state, light_palette).unwrap();
        let size = match presented {
            fid_shell::PresentedFrame::GpuTextureView { size, .. }
            | fid_shell::PresentedFrame::SoftwareRgba { size, .. } => size,
        };
        assert_eq!(size, (1920, 1080));
    }
    assert_eq!(vp.metrics().render_3d_passes, 1);
    assert_eq!(vp.metrics().target_rebuilds, 1);
    assert_eq!(vp.metrics().interactive_readbacks, 0);

    // 100 UI-only hover/scroll frames on adjacent panels -> ZERO delta 3D passes!
    for _ in 0..100 {
        let _ = vp.present(state, light_palette).unwrap();
    }
    assert_eq!(vp.metrics().render_3d_passes, 1, "UI-only frames must trigger zero 3D render passes");
    assert_eq!(vp.metrics().ui_only_cache_hits, 100);
    assert_eq!(vp.metrics().target_rebuilds, 1);
    assert_eq!(vp.metrics().interactive_readbacks, 0);

    // Input forwarding into camera controller & pick resolver (REQ-004).
    let mut cam_sink = RecordingCamera::default();
    let mut pick_sink = RecordingPicker::default();
    assert!(!vp.forward_input(
        ViewportInputEvent::PointerDown { x_px: 960.0, y_px: 540.0, button: 0 },
        &mut cam_sink,
        &mut pick_sink
    ));
    assert_eq!(pick_sink.picks, vec![(960.0, 540.0)]);
    assert!(vp.forward_input(ViewportInputEvent::Wheel { delta_y: -120.0 }, &mut cam_sink, &mut pick_sink));
    assert_eq!(cam_sink.orbit_count, 1);

    // Each dirty dimension triggers exactly +1 3D render pass.
    camera.eye[0] += 5.0;
    state.camera_hash = camera.hash();
    let _ = vp.present(state, light_palette).unwrap();
    assert_eq!(vp.metrics().render_3d_passes, 2);
    assert_eq!(vp.metrics().target_rebuilds, 1);

    state.scene_digest = fid_shell::sample_scene_digest(2);
    let _ = vp.present(state, light_palette).unwrap();
    assert_eq!(vp.metrics().render_3d_passes, 3);
    assert_eq!(vp.metrics().target_rebuilds, 1);

    state.streaming_epoch = 2;
    let _ = vp.present(state, light_palette).unwrap();
    assert_eq!(vp.metrics().render_3d_passes, 4);
    assert_eq!(vp.metrics().target_rebuilds, 1);

    let _ = vp.present(state, dark_palette).unwrap();
    assert_eq!(vp.metrics().render_3d_passes, 5);
    assert_eq!(vp.metrics().target_rebuilds, 1);

    state.physical_size = (1280, 720);
    let _ = vp.present(state, dark_palette).unwrap();
    assert_eq!(vp.metrics().render_3d_passes, 6);
    assert_eq!(vp.metrics().target_rebuilds, 2);
    assert_eq!(vp.metrics().interactive_readbacks, 0);
}

// ------------------------------------------------------------------ AC-6 (Real LocalPort + EdgeIndex + SceneGraph)

const TEST_MANIFEST_DIGEST: Digest = Digest([0x42; 32]);

fn test_manifests() -> Manifests {
    Manifests { registry: TEST_MANIFEST_DIGEST, kernel: Digest([0x11; 32]), kernel_state: None }
}

fn gui_action_def(id: &str, title: &str, side_effect: &str, lifecycle: &str) -> CommandDef {
    let json = format!(
        r#"{{"id":"{id}","major":1,"title":"{title}","description":"Shell action {title}",
"params_schema":{{"type":"object","additionalProperties":false,"properties":{{}}}},
"result_schema":{{"type":"object"}},"side_effect":"{side_effect}","mcp_projection":"exposed","determinism":"D0",
"idempotency":"none","fs_effect":"none","undo":"not_undoable","preconditions":[],"effects":[],
"algorithms":[],"exposure":["cli","gui","mcp"],"human_only":false,"network":"none","cli_bare":false,
"lifecycle":{{"state":"{lifecycle}","since":"2026-12-07"}},"web":"available"}}"#
    );
    CommandDef::from_value(parse(json.as_bytes()).unwrap()).unwrap()
}

struct ComputedActionHandler {
    action_name: &'static str,
}

impl Handler for ComputedActionHandler {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Ok(Vec::new())
    }
    fn run_with_result(
        &self,
        _view: &dyn StateView,
        _params: &ValidParams,
        _ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let mut m = BTreeMap::new();
        m.insert("action".to_string(), CValue::Str(self.action_name.to_string()));
        Ok((Vec::new(), Some(CValue::Obj(m))))
    }
}

struct DepQueryHandler {
    index: Arc<EdgeIndex>,
}

impl Handler for DepQueryHandler {
    fn run(&self, _view: &dyn StateView, _params: &ValidParams, _ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Ok(Vec::new())
    }
    fn run_with_result(
        &self,
        _view: &dyn StateView,
        params: &ValidParams,
        _ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let req = ShowDependencies::from_value(params.value())
            .map_err(|e| HandlerError::Failed(Detail::new(&e.to_string())))?;
        let deps =
            show_dependencies(&self.index, &req).map_err(|e| HandlerError::Failed(Detail::new(&e.to_string())))?;
        Ok((Vec::new(), Some(deps.to_value())))
    }
}

struct NoJournal;

impl RecordJournal for NoJournal {
    fn tail(&self) -> Result<Option<(u64, Digest)>, BusError> {
        Ok(None)
    }
    fn branch_head(&self, _branch: &str) -> Result<Option<Digest>, BusError> {
        Ok(None)
    }
    fn append(&self, _req: AppendRequest) -> Result<EntryHash, AppendFailure> {
        Err(AppendFailure {
            error: BusError::Internal(InternalReason::JournalUnavailable, Detail::new("read-only test journal")),
            outcome: AppendOutcome::NotAppended,
        })
    }
}

struct TestStateView {
    entities: BTreeMap<EntityId, CValue>,
}

impl StateView for TestStateView {
    fn entity(&self, id: &EntityId) -> Option<EntityRef<'_>> {
        self.entities.get_key_value(id).map(|(k, body)| EntityRef { id: k, kind: "element", body })
    }
    fn head(&self) -> Digest {
        GENESIS_PREV
    }
    fn setting(&self, _key: &SettingKey) -> Option<CValue> {
        None
    }
}

struct TestParts {
    entities: Arc<BTreeMap<EntityId, CValue>>,
}

impl CallParts for TestParts {
    fn inputs(&self, _channel: &dyn Channel) -> Result<(Box<dyn StateView>, Box<dyn PredContext>), BusError> {
        Ok((Box::new(TestStateView { entities: (*self.entities).clone() }), Box::new(NoRoots)))
    }
}

struct TestBusEnv {
    mono: AtomicU64,
}

impl BusEnv for TestBusEnv {
    fn now(&self) -> EntryTime {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let mono_ns = self.mono.fetch_add(1, Ordering::SeqCst) + 1;
        EntryTime { utc: format_utc(since), mono_ns, sync: "ntp".into() }
    }
    fn seed(&self) -> u64 {
        42
    }
    fn request_id(&self) -> Result<RequestId, BusError> {
        let n = u128::from(self.mono.fetch_add(1, Ordering::SeqCst));
        RequestId::from_uuid(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000u128 | (n & 0xffff_ffff)))
    }
}

struct TestClock(u64);

impl UpgradeClock for TestClock {
    fn now(&mut self) -> EntryTime {
        self.0 += 1_000_000;
        EntryTime { utc: "2026-12-07T00:00:00Z".into(), mono_ns: self.0, sync: "ntp".into() }
    }
}

#[test]
fn ac6_focus_mode_action_strip_and_readonly_dep_graph_lens_via_real_local_port() {
    let root = repo_root();

    // 1. Focus mode (F11 / Tab) keeps HUD chips and pinned recording chip visible while hiding chrome.
    let mut focus = FocusModeState::new(vec![
        HudChip::new("drf", "DRF", "A|B|C"),
        HudChip::new("sel", "Selection", "Bore Cylinder"),
    ]);
    focus.set_recording_chip(Some(HudChip::new("rec", "REC", "00:42")));
    assert!(focus.chrome_visible());
    assert!(focus.handle_key("F11", false));
    assert!(!focus.chrome_visible());
    assert!(focus.hud_chips_visible());
    assert!(focus.recording_chip_visible());
    assert!(!focus.handle_key("Tab", false));
    assert!(focus.handle_key("Tab", true));
    assert!(focus.chrome_visible());

    // 2. Build REAL EdgeIndex DAG: cad -> scan -> feature -> gdt.
    let cad_id = Uuid::parse("01936f00-0000-7000-8000-000000000101").unwrap();
    let scan_id = Uuid::parse("01936f00-0000-7000-8000-000000000102").unwrap();
    let feat_id = Uuid::parse("01936f00-0000-7000-8000-000000000103").unwrap();
    let gdt_id = Uuid::parse("01936f00-0000-7000-8000-000000000104").unwrap();

    let mut edge_index = EdgeIndex::new();
    edge_index
        .apply(&[
            EdgesSet::new(cad_id, vec![]).unwrap(),
            EdgesSet::new(scan_id, vec![cad_id]).unwrap(),
            EdgesSet::new(feat_id, vec![scan_id]).unwrap(),
            EdgesSet::new(gdt_id, vec![feat_id]).unwrap(),
        ])
        .unwrap();
    let edge_index = Arc::new(edge_index);

    // 3. Build REAL Registry Manifest + REAL fid-bus LocalPort.
    let action_specs = [
        ("demo.fit", "Fit Cylinder", "R0", "active"),
        ("demo.pick", "Pick Surface", "R0", "active"),
        ("demo.datum", "Inspect Datum", "R0", "active"),
        ("demo.position", "Check Position", "R0", "active"),
        ("demo.plan", "Show Plan", "R0", "active"),
        ("demo.hidden", "Hidden Command", "R0", "hidden"),
        ("demo.mutate", "Mutate Project", "W2", "active"),
    ];
    let mut defs: Vec<CommandDef> =
        action_specs.iter().map(|(id, title, se, lc)| gui_action_def(id, title, se, lc)).collect();
    defs.push(dep_command_def().unwrap());

    let catalogue =
        Catalogue::from_json(&fs::read(root.join("fixtures/core/bus/unit/catalogue.json")).unwrap()).unwrap();
    let decls: Vec<CommandDecl> = defs.iter().map(|d| CommandDecl(d.to_value())).collect();
    let exported_manifest = export_with(&decls, &catalogue).expect("export verified Registry Manifest");

    let table = CommandTable::build(TEST_MANIFEST_DIGEST, defs.clone(), catalogue, &ContextTypes::new()).unwrap();
    assert!(table.compile_errors().is_empty(), "{:?}", table.compile_errors());

    let mut handlers = HandlerSet::new();
    for (idx, d) in defs.into_iter().enumerate() {
        if d.id == "project.show_dependencies" {
            handlers.register(d, Box::new(DepQueryHandler { index: Arc::clone(&edge_index) })).unwrap();
        } else {
            let name = action_specs[idx].0;
            handlers.register(d, Box::new(ComputedActionHandler { action_name: name })).unwrap();
        }
    }

    let mut state_entities = BTreeMap::new();
    for id in [cad_id, scan_id, feat_id, gdt_id] {
        state_entities.insert(EntityId::new(&id.to_string()).unwrap(), CValue::Obj(BTreeMap::new()));
    }

    let alog_tmp = TempDirGuard::new("ac6-alog");
    let activity =
        Arc::new(ActivityLog::new(alog_tmp.path().join("alog"), ActivityLogConfig::default(), test_manifests()));
    let bus = Bus::new(BusParts {
        table: Arc::new(table),
        handlers,
        router: Arc::new(SessionRouter::new(BranchName::parse("main").unwrap())),
        journal: Arc::new(NoJournal),
        streams: Streams::new(activity),
        env: Arc::new(TestBusEnv { mono: AtomicU64::new(1) }),
        stream: "record".to_string(),
        manifests: test_manifests(),
    });
    let local_bus = Arc::new(LocalBus::new(bus, Arc::new(TestParts { entities: Arc::new(state_entities) }), None));
    let session_host =
        Arc::new(SessionHost::new(OsUser::new("shell-user").unwrap(), None, Box::new(TestClock(1_000_000))).unwrap());
    let local_port: LocalPort =
        session_host.open(PortKind::Cli, SessionId::new("shell-gui-test").unwrap(), Arc::clone(&local_bus)).unwrap();

    let mut shell_bus =
        ShellBus::new(Box::new(local_port)).with_manifest_bytes(&exported_manifest.bytes).expect("load manifest");

    // 4. ContextActionStrip filters out hidden commands & dispatches slots 1..=5 strictly via ShellBus::submit.
    let empty_obj = CValue::Obj(BTreeMap::new());
    let preferred = vec![
        (CommandId::parse("demo.hidden@1").unwrap(), empty_obj.clone()),
        (CommandId::parse("demo.fit@1").unwrap(), empty_obj.clone()),
        (CommandId::parse("demo.pick@1").unwrap(), empty_obj.clone()),
        (CommandId::parse("demo.datum@1").unwrap(), empty_obj.clone()),
        (CommandId::parse("demo.position@1").unwrap(), empty_obj.clone()),
        (CommandId::parse("demo.plan@1").unwrap(), empty_obj.clone()),
    ];
    let strip = ContextActionStrip::from_projection("bore_cylinder", shell_bus.manifest().unwrap(), &preferred);
    assert_eq!(strip.actions().len(), 5, "hidden command must be skipped leaving 5 active GUI actions");
    assert_eq!(strip.actions()[0].command_id.as_str(), "demo.fit@1");
    assert_eq!(strip.actions()[4].command_id.as_str(), "demo.plan@1");

    for slot in 1..=5u8 {
        let env = strip.invoke_slot(slot, &mut shell_bus).expect("invoke contextual action slot");
        assert_eq!(env.outcome, Outcome::Computed, "slot {slot} failed: {env:?}");
    }
    assert!(matches!(strip.invoke_slot(0, &mut shell_bus), Err(ShellError::InvalidActionSlot(0))));
    assert!(matches!(strip.invoke_slot(6, &mut shell_bus), Err(ShellError::InvalidActionSlot(6))));

    let expected_cmds: Vec<&str> = vec!["demo.fit@1", "demo.pick@1", "demo.datum@1", "demo.position@1", "demo.plan@1"];
    let actual_cmds: Vec<&str> = shell_bus.submitted_commands().iter().map(CommandId::as_str).collect();
    assert_eq!(actual_cmds, expected_cmds);

    // 5. ShellBus::query refuses W2 command before even reaching LocalPort!
    let w2_err = shell_bus.query(CommandId::parse("demo.mutate@1").unwrap(), empty_obj);
    assert!(matches!(w2_err, Err(ShellError::QueryMutated { .. })));
    assert_eq!(shell_bus.submitted_commands().len(), 5, "refused W2 query must not be submitted");

    // 6. Read-only DepGraphLens queries real EdgeIndex via ShellBus::query + SceneGraph stale flags.
    let mut scene = SceneGraph::new();
    scene.mark_outdated(&[feat_id, gdt_id]).unwrap();

    let entities = vec![
        (cad_id, "Bracket CAD".to_string(), DepStage::Cad),
        (scan_id, "Scan Cloud 01".to_string(), DepStage::Scan),
        (feat_id, "Bore Cylinder".to_string(), DepStage::Feature),
        (gdt_id, "Position 0.100".to_string(), DepStage::Gdt),
    ];

    let mut lens = DepGraphLens::default();
    assert!(!lens.is_visible());
    assert!(lens.toggle());
    lens.refresh_from_bus(&mut shell_bus, &scene, &entities).expect("refresh DepGraphLens");

    assert_eq!(lens.nodes().len(), 4);
    assert_eq!(lens.stale_count(), 2);
    assert!(!lens.nodes()[&cad_id].stale);
    assert!(!lens.nodes()[&scan_id].stale);
    assert!(lens.nodes()[&feat_id].stale);
    assert!(lens.nodes()[&gdt_id].stale);

    let expected_edges: BTreeSet<DepLensEdge> = [
        DepLensEdge { from: cad_id, to: scan_id },
        DepLensEdge { from: scan_id, to: feat_id },
        DepLensEdge { from: feat_id, to: gdt_id },
    ]
    .into_iter()
    .collect();
    assert_eq!(lens.edges(), &expected_edges);

    // Selecting a node is strictly read-only (zero commits, zero extra bus calls).
    let before_calls = shell_bus.submitted_commands().len();
    let inspected = lens.select_for_inspection(gdt_id).expect("inspect gdt node");
    assert!(inspected.stale);
    assert_eq!(shell_bus.submitted_commands().len(), before_calls);
    assert_eq!(shell_bus.last_committed_head(), None);
}

// ------------------------------------------------------------------ Out-of-process fid-northstar audit-ui + Falsifiability

#[test]
fn audit_ui_matrix_passes_out_of_process_and_is_falsifiable() {
    let root = repo_root();
    let tmp = TempDirGuard::new("audit-ui-matrix");
    let out_dir = tmp.path();

    let summary = export_audit_matrix(&root, out_dir).expect("export 4x4 fid-shell audit-ui matrix");
    assert_eq!(summary.frames_exported, 16);
    assert_eq!(summary.status_pairs_exported, 8);
    assert_eq!(MATRIX_SCALES_PCT, [75, 100, 150, 200]);

    let northstar = resolve_fid_northstar_bin();
    let output = Command::new(northstar)
        .arg("audit-ui")
        .arg(out_dir)
        .args(["--require-matrix", "--json"])
        .stdin(Stdio::null())
        .output()
        .expect("run fid-northstar audit-ui");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "fid-northstar audit-ui --require-matrix failed ({:?}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status.code()
    );

    let report = parse(stdout.as_bytes()).expect("parse audit-ui JSON report");
    let CValue::Obj(obj) = report else {
        panic!("expected JSON object from audit-ui");
    };
    assert_eq!(obj.get("passed"), Some(&CValue::Bool(true)), "report: {stdout}");
    assert_eq!(obj.get("matrix_complete"), Some(&CValue::Bool(true)), "report: {stdout}");
    assert_eq!(obj.get("frames_audited"), Some(&CValue::Num(16.0)), "report: {stdout}");
    assert_eq!(obj.get("a11y_format"), Some(&CValue::Str("canonical".to_string())), "report: {stdout}");
    assert_eq!(obj.get("a11y_completeness_pct"), Some(&CValue::Num(100.0)), "report: {stdout}");
    assert_eq!(obj.get("cvd_moonshot_35_met"), Some(&CValue::Bool(true)), "report: {stdout}");
    assert_eq!(obj.get("findings"), Some(&CValue::Arr(Vec::new())), "expected 0 findings: {stdout}");

    // Negative falsifiability control: shrink one interactive button on floor-75 below 44 px -> exit 1 NS-LAY-TARGET.
    let floor_layout_path = out_dir.join("layouts/floor-75.json");
    let raw_layout = fs::read(&floor_layout_path).unwrap();
    let mut parsed_layout = parse(&raw_layout).unwrap();
    let mut mutated = false;
    if let CValue::Obj(ref mut root_obj) = parsed_layout {
        if let Some(CValue::Arr(ref mut boxes)) = root_obj.get_mut("boxes") {
            for b in boxes.iter_mut() {
                if let CValue::Obj(ref mut bobj) = b {
                    if bobj.get("id") == Some(&CValue::Str("shell.toolbar/save_btn".to_string())) {
                        if let Some(CValue::Obj(ref mut rect)) = bobj.get_mut("rect") {
                            rect.insert("w".to_string(), CValue::Num(30.0));
                            rect.insert("h".to_string(), CValue::Num(30.0));
                            mutated = true;
                        }
                    }
                }
            }
        }
    }
    assert!(mutated, "failed to locate shell.toolbar/save_btn in layouts/floor-75.json");
    let mutated_bytes = fid_canon::to_canonical_bytes(&parsed_layout).unwrap();
    fs::write(&floor_layout_path, mutated_bytes).unwrap();

    let neg = Command::new(northstar)
        .arg("audit-ui")
        .arg(out_dir)
        .args(["--require-matrix", "--json"])
        .stdin(Stdio::null())
        .output()
        .expect("run fid-northstar audit-ui negative control");
    assert_eq!(
        neg.status.code(),
        Some(1),
        "expected exit 1 on 30x30 px floor-75 hit target; got {:?}\nstdout:\n{}",
        neg.status.code(),
        String::from_utf8_lossy(&neg.stdout)
    );
    let neg_stdout = String::from_utf8_lossy(&neg.stdout);
    assert!(
        neg_stdout.contains("NS-LAY-TARGET"),
        "expected NS-LAY-TARGET finding in negative control output:\n{neg_stdout}"
    );
}

/// A locked command is offered disabled with the reason in every panel, and others as before.
#[test]
fn a_command_lock_disables_the_actions_of_its_commands_only() {
    let [write, read] = ["journal.undo@1", "journal.list_branches@1"].map(|c| CommandId::parse(c).unwrap());
    let mut host = DockHost::new(1);
    let (w, r) = (write.clone(), read.clone());
    let id = PanelId::parse("viz.locked").unwrap();
    host.register(PanelDecl {
        id: id.clone(),
        owning_crate: "fid-shell".into(),
        title: MessageId::parse("panel.viz.rail.title").unwrap(),
        default_area: DockArea::Center,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(move |ui| {
            let label = MessageId::parse("panel.viz.rail.title").unwrap();
            ui.ax_action("write", label.clone(), w.clone(), "enabled");
            ui.ax_action("read", label, r.clone(), "enabled");
        }),
    })
    .unwrap();
    let states = |host: &mut DockHost| {
        let nodes = host.render_panel(&id).unwrap();
        nodes.iter().map(|n| (n.ax.disabled, n.ax.description.clone())).collect::<Vec<_>>()
    };
    assert_eq!(states(&mut host), [(false, None), (false, None)]);
    let reason = "Only to look at.".to_string();
    host.set_command_lock(Some(fid_shell::CommandLock { commands: [write].into(), reason: reason.clone() }));
    assert_eq!(states(&mut host), [(true, Some(reason)), (false, None)]);
    host.set_command_lock(None);
    assert_eq!(states(&mut host), [(false, None), (false, None)]);
}
