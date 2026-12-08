//! Integration tests for `VIZ.SHELL.DOCK.LAYOUT` inside `fid-shell` (`AC-1`, `AC-2`, `AC-3`, `AC-5`,
//! C6 untrusted names, negative origins, re-docking, and `< 50 ms` apply budget).

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::schema::{Compiled, Hooks, RefLookup};
use fid_canon::{parse, CValue};
use fid_shell::{
    adapt_dock_state, built_in_layouts, export_layouts_json, DockHost, DockState, DockTree, LayoutCatalog, LayoutError,
    LayoutId, LayoutName, LayoutOrigin, LayoutRecord, MonitorSpec, PanelHost, PanelId, PrimaryWindowGeometry,
    RedockMode, ScreenConfig, SplitAxis, WindowRect, BUILD_TIME_LAYOUTS_JSON, BUILTIN_LAYOUT_INSPECTOR,
    BUILTIN_LAYOUT_PROGRAMMER, BUILTIN_LAYOUT_REVIEWER, DEMO_PANEL_RESULTS, DEMO_PANEL_TREE, DEMO_PANEL_VIEWPORT,
};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-shell-dock-layout-{tag}-{}-{id}", std::process::id()));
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

struct NoSchemaHooks;

impl Hooks for NoSchemaHooks {
    fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no quantities")))
    }
    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

// ------------------------------------------------------------------ AC-5

#[test]
fn ac5_layouts_json_validates_against_schema_and_app_manifest() {
    let root = repo_root();
    let schema_bytes = fs::read(root.join("schemas/layouts-1.json")).expect("read schemas/layouts-1.json");
    let schema_val = parse(&schema_bytes).expect("parse schemas/layouts-1.json");
    let compiled = Compiled::compile(&schema_val).expect("compile schemas/layouts-1.json via Draft 2020-12 validator");

    let exported_bytes = export_layouts_json().expect("export_layouts_json");

    // 1. Build-time OUT_DIR/layouts.json equals runtime export_layouts_json() byte-for-byte.
    assert_eq!(
        BUILD_TIME_LAYOUTS_JSON.as_bytes(),
        exported_bytes.as_slice(),
        "build.rs OUT_DIR/layouts.json must equal export_layouts_json() byte-for-byte"
    );

    // 2. CLI binary `fid-shell-export layouts` writes byte-identical canonical layouts.json.
    let cli_tmp = TempDirGuard::new("ac5-layouts-cli");
    let out_layouts = cli_tmp.path().join("layouts.json");
    let export_bin = env!("CARGO_BIN_EXE_fid-shell-export");
    let status = Command::new(export_bin)
        .arg("layouts")
        .arg(&out_layouts)
        .stdin(Stdio::null())
        .status()
        .expect("run fid-shell-export layouts");
    assert!(status.success(), "fid-shell-export layouts failed");
    let cli_bytes = fs::read(&out_layouts).expect("read CLI layouts.json");
    assert_eq!(cli_bytes, exported_bytes);

    // 2b. Symlink refusal on `fid-shell-export layouts`.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let sym_target = cli_tmp.path().join("target.json");
        let sym_link = cli_tmp.path().join("layouts-link.json");
        symlink(&sym_target, &sym_link).expect("create symlink");
        let sym_status = Command::new(export_bin)
            .arg("layouts")
            .arg(&sym_link)
            .stdin(Stdio::null())
            .status()
            .expect("run fid-shell-export layouts on symlink");
        assert!(!sym_status.success(), "fid-shell-export layouts must refuse symlink output");
        assert!(!sym_target.exists(), "refused symlink must not create target file");
    }

    // 3. Validate build-time, runtime, CLI export, AND existing fixtures/manifest/layouts.json
    //    against BOTH schemas/layouts-1.json AND fid_app_manifest::read_id_list!
    let manifest_fixture_bytes = fs::read(root.join("fixtures/manifest/layouts.json")).unwrap();
    for (label, bytes, expected_ids) in [
        (
            "runtime export_layouts_json",
            exported_bytes.as_slice(),
            vec![BUILTIN_LAYOUT_INSPECTOR, BUILTIN_LAYOUT_PROGRAMMER, BUILTIN_LAYOUT_REVIEWER],
        ),
        (
            "build.rs OUT_DIR/layouts.json",
            BUILD_TIME_LAYOUTS_JSON.as_bytes(),
            vec![BUILTIN_LAYOUT_INSPECTOR, BUILTIN_LAYOUT_PROGRAMMER, BUILTIN_LAYOUT_REVIEWER],
        ),
        (
            "CLI fid-shell-export layouts",
            cli_bytes.as_slice(),
            vec![BUILTIN_LAYOUT_INSPECTOR, BUILTIN_LAYOUT_PROGRAMMER, BUILTIN_LAYOUT_REVIEWER],
        ),
        (
            "fixtures/manifest/layouts.json",
            manifest_fixture_bytes.as_slice(),
            vec!["inspect.default", "report.default"],
        ),
    ] {
        let val = parse(bytes).expect("parse layouts.json");
        if let Err(err) = compiled.evaluate(&val, &NoSchemaHooks) {
            panic!(
                "{label} failed schemas/layouts-1.json validation: {} at {} ({})",
                err.keyword, err.pointer, err.message
            );
        }
        let ids = fid_app_manifest::read_id_list(bytes, "fid.layouts", "layouts")
            .unwrap_or_else(|e| panic!("{label} rejected by fid_app_manifest::read_id_list: {e}"));
        let want: BTreeSet<String> = expected_ids.into_iter().map(str::to_string).collect();
        assert_eq!(ids, want, "{label} layout ID set mismatch");
    }

    // Confirm Inspector, Programmer, and Reviewer names appear verbatim in layouts.json.
    let parsed_val = parse(&exported_bytes).unwrap();
    let CValue::Obj(root_obj) = parsed_val else { panic!("root obj") };
    let Some(CValue::Arr(items)) = root_obj.get("layouts") else { panic!("layouts arr") };
    let names: Vec<&str> = items
        .iter()
        .map(|it| match it {
            CValue::Obj(m) => match m.get("name") {
                Some(CValue::Str(s)) => s.as_str(),
                _ => panic!("missing name"),
            },
            _ => panic!("item not obj"),
        })
        .collect();
    assert_eq!(names, vec!["Inspector", "Programmer", "Reviewer"]);

    // 4. Negative schema validation cases.
    for (label, bad_json) in [
        (
            "bad layout id",
            r#"{"format":"fid.layouts","layouts":[{"id":"BadID","name":"Bad","panels":["viz.tree"]}],"version":1}"#,
        ),
        (
            "wrong version",
            r#"{"format":"fid.layouts","layouts":[{"id":"inspect.default","name":"Inspector","panels":["viz.tree"]}],"version":2}"#,
        ),
        (
            "wrong format",
            r#"{"format":"fid.other","layouts":[{"id":"inspect.default","name":"Inspector","panels":["viz.tree"]}],"version":1}"#,
        ),
        (
            "extra top-level key",
            r#"{"extra":true,"format":"fid.layouts","layouts":[{"id":"inspect.default","name":"Inspector","panels":["viz.tree"]}],"version":1}"#,
        ),
        ("empty layouts array", r#"{"format":"fid.layouts","layouts":[],"version":1}"#),
        (
            "empty name",
            r#"{"format":"fid.layouts","layouts":[{"id":"inspect.default","name":"","panels":["viz.tree"]}],"version":1}"#,
        ),
        (
            "bad panel id",
            r#"{"format":"fid.layouts","layouts":[{"id":"inspect.default","name":"Inspector","panels":["BadPanel"]}],"version":1}"#,
        ),
        (
            "duplicate panel id",
            r#"{"format":"fid.layouts","layouts":[{"id":"inspect.default","name":"Inspector","panels":["viz.tree","viz.tree"]}],"version":1}"#,
        ),
        (
            "duplicate layout item",
            r#"{"format":"fid.layouts","layouts":[{"id":"inspect.default","name":"Inspector","panels":["viz.tree"]},{"id":"inspect.default","name":"Inspector","panels":["viz.tree"]}],"version":1}"#,
        ),
    ] {
        let val = parse(bad_json.as_bytes()).unwrap();
        assert!(compiled.evaluate(&val, &NoSchemaHooks).is_err(), "expected schema rejection for {label}");
    }
}

// ------------------------------------------------------------------ AC-1

#[test]
fn ac1_same_screen_roundtrip_reproduces_exact_dock_and_host_snapshot_bytes() {
    let root = repo_root();
    let single_bytes = fs::read(root.join("fixtures/viz/layout/monitors-single-1080p.json")).unwrap();
    let screen = ScreenConfig::from_json_bytes(&single_bytes).expect("parse 1080p monitor fixture");

    let mut host = DockHost::new(1);
    host.register_demo_panels().unwrap();
    let vp = PanelId::parse(DEMO_PANEL_VIEWPORT).unwrap();
    let tree = PanelId::parse(DEMO_PANEL_TREE).unwrap();
    let res = PanelId::parse(DEMO_PANEL_RESULTS).unwrap();

    // Custom arrangement: primary rect + split + floating window + explicit focus on viz.tree.
    let saved_primary_rect = WindowRect { x: 40, y: 24, width: 1840, height: 1020 };
    host.set_primary_window_geometry(0, saved_primary_rect).unwrap();
    host.split_panel(&vp, &tree, SplitAxis::Horizontal, 3200).unwrap();
    let _ = host.float_panel(&res, 0, WindowRect { x: 1100, y: 500, width: 700, height: 480 }).unwrap();
    host.focus(&tree).unwrap();

    let saved_dock_bytes = DockState::capture(&host, &screen).unwrap().canonical_bytes().unwrap();
    let saved_host_snapshot = host.snapshot_canonical_json().unwrap();

    let mut catalog = LayoutCatalog::new_with_builtins().unwrap();
    let planned_save = catalog.plan_save(&host, &screen, &LayoutName::parse("Review").unwrap(), None).unwrap();
    assert_eq!(planned_save.record.id.as_str(), "user.review");
    catalog.install_user_layout(planned_save.record.clone()).unwrap();

    // Scramble panels, focus, floating windows, and primary geometry completely.
    host.redock_panel(&res, &vp, RedockMode::Tab).unwrap();
    host.split_panel(&tree, &vp, SplitAxis::Vertical, 6100).unwrap();
    host.focus(&res).unwrap();
    host.set_primary_window_geometry(0, WindowRect { x: 200, y: 120, width: 1200, height: 800 }).unwrap();
    assert_ne!(DockState::capture(&host, &screen).unwrap().canonical_bytes().unwrap(), saved_dock_bytes);
    assert_ne!(host.snapshot_canonical_json().unwrap(), saved_host_snapshot);

    // Apply saved layout on identical fake 1920x1080 monitor.
    let planned_apply = catalog.plan_apply(&host, &screen, &planned_save.record.id).unwrap();
    assert!(!planned_apply.adapted);
    assert!(planned_apply.skipped.is_empty());
    let applied = LayoutCatalog::apply_to_host(&mut host, &planned_apply).unwrap();
    assert_eq!(applied.digest, planned_save.digest);

    // BOTH DockState canonical bytes AND DockHost::snapshot_canonical_json match byte for byte!
    assert_eq!(DockState::capture(&host, &screen).unwrap().canonical_bytes().unwrap(), saved_dock_bytes);
    assert_eq!(host.snapshot_canonical_json().unwrap(), saved_host_snapshot);
    assert_eq!(host.primary_rect(), Some(saved_primary_rect));
    assert_eq!(host.focused(), Some(&tree));
}

// ------------------------------------------------------------------ AC-2

#[test]
fn ac2_dual_monitor_to_1366x768_and_hidpi_negative_origin_adaptation() {
    let root = repo_root();
    let dual =
        ScreenConfig::from_json_bytes(&fs::read(root.join("fixtures/viz/layout/monitors-dual-1080p.json")).unwrap())
            .unwrap();
    let laptop =
        ScreenConfig::from_json_bytes(&fs::read(root.join("fixtures/viz/layout/monitors-laptop-768p.json")).unwrap())
            .unwrap();
    let hidpi_neg = ScreenConfig::from_json_bytes(
        &fs::read(root.join("fixtures/viz/layout/monitors-hidpi-neg-origin.json")).unwrap(),
    )
    .unwrap();

    let mut host = DockHost::new(1);
    host.register_demo_panels().unwrap();
    let tree = PanelId::parse(DEMO_PANEL_TREE).unwrap();
    let res = PanelId::parse(DEMO_PANEL_RESULTS).unwrap();
    // Primary on monitor 1 (which disappears on laptop!), floating windows on monitor 1.
    host.set_primary_window_geometry(1, WindowRect { x: 1920, y: 0, width: 1920, height: 1040 }).unwrap();
    let _ = host.float_panel(&res, 1, WindowRect { x: 2400, y: 140, width: 1100, height: 760 }).unwrap();
    let _ = host.float_panel(&tree, 1, WindowRect { x: 3500, y: 600, width: 280, height: 220 }).unwrap();

    let mut catalog = LayoutCatalog::new_with_builtins().unwrap();
    let saved = catalog.plan_save(&host, &dual, &LayoutName::parse("Dual Station").unwrap(), None).unwrap();
    catalog.install_user_layout(saved.record.clone()).unwrap();

    // Apply dual-monitor layout onto single 1366x768 laptop monitor.
    let start = Instant::now();
    let planned = catalog.plan_apply(&host, &laptop, &saved.record.id).unwrap();
    let result = LayoutCatalog::apply_to_host(&mut host, &planned).unwrap();
    let elapsed_ms = start.elapsed().as_millis();
    assert!(elapsed_ms < 50, "apply_layout exceeded 50 ms budget: {elapsed_ms} ms");
    assert!(result.adapted);
    assert!(result.skipped.is_empty());

    let restored = DockState::capture(&host, &laptop).unwrap();
    assert!(
        restored.all_windows_inside_work_areas(&laptop),
        "every primary and floating window must lie strictly inside laptop 1366x728 work area: {restored:?}"
    );
    // Small floating window (280x220 -> 199x154 < 240x180) must have been re-docked into primary!
    assert_eq!(host.floating_windows().len(), 1);
    assert!(host.primary_tree().is_some_and(|t| t.contains(&tree)));
    // Every registered panel is open and reachable.
    let open: BTreeSet<PanelId> = host.open_panel_ids().into_iter().collect();
    assert_eq!(open.len(), 3);
    assert!(host.hidden_panels().is_empty());

    // Same resolution but different scale factor (100% -> 150%) MUST trigger adaptation (`REQ-001`, `REQ-003`).
    let single_100 = ScreenConfig::single(1920, 1080, 10_000).unwrap();
    let single_150 = ScreenConfig::single(1920, 1080, 15_000).unwrap();
    let builtins = built_in_layouts().unwrap();
    let (adapted_hidpi, did_adapt) =
        adapt_dock_state(&builtins[0].dock, &single_100.fingerprint().unwrap(), &single_150).unwrap();
    assert!(did_adapt);
    assert!(adapted_hidpi.all_windows_inside_work_areas(&single_150));

    // Negative-origin HiDPI multi-monitor target clamps strictly inside negative work area.
    let (adapted_neg, did_adapt_neg) = adapt_dock_state(&saved.record.dock, &saved.record.screen, &hidpi_neg).unwrap();
    assert!(did_adapt_neg);
    assert!(adapted_neg.all_windows_inside_work_areas(&hidpi_neg));
    assert_eq!(adapted_neg.primary_window.monitor_index, 1);
    assert!(hidpi_neg.work_area_contains(adapted_neg.primary_window.monitor_index, adapted_neg.primary_window.rect));
}

// ------------------------------------------------------------------ AC-3

#[test]
fn ac3_unregistered_rpt_designer_is_skipped_and_last_viewport_preserved() {
    let root = repo_root();
    let fixture_bytes = fs::read(root.join("fixtures/viz/layout/layout-with-rpt-designer.json")).unwrap();
    let rec = LayoutRecord::from_json_bytes(&fixture_bytes).expect("parse layout-with-rpt-designer.json");
    assert_eq!(rec.id.as_str(), "user.with_designer");

    let mut catalog = LayoutCatalog::new_with_builtins().unwrap();
    catalog.install_user_layout(rec.clone()).unwrap();

    let screen = ScreenConfig::default_reference();
    let mut host = DockHost::new(1);
    host.register_demo_panels().unwrap();

    let planned = catalog.plan_apply(&host, &screen, &rec.id).unwrap();
    let applied = LayoutCatalog::apply_to_host(&mut host, &planned).unwrap();
    assert!(!applied.adapted);
    assert_eq!(applied.skipped, vec![PanelId::parse("rpt.designer").unwrap()]);
    assert_eq!(host.open_panel_ids().len(), 3);
    assert!(host.hidden_panels().is_empty());

    // Layout referencing ONLY unregistered panels (omitting viz.viewport) still preserves LastViewport.
    let ghost_only_dock = DockState {
        primary_window: PrimaryWindowGeometry {
            monitor_index: 0,
            rect: WindowRect { x: 0, y: 0, width: 1920, height: 1080 },
        },
        primary: Some(DockTree::Split {
            axis: SplitAxis::Horizontal,
            ratio_bps: 5000,
            first: Box::new(DockTree::single(PanelId::parse("rpt.designer").unwrap())),
            second: Box::new(DockTree::single(PanelId::parse("cmm.probe_plan").unwrap())),
        }),
        floating: Vec::new(),
        focused: Some(PanelId::parse("rpt.designer").unwrap()),
    };
    let ghost_rec = LayoutRecord::new(
        LayoutId::parse("user.ghosts").unwrap(),
        LayoutName::parse("Ghosts Only").unwrap(),
        LayoutOrigin::User,
        ghost_only_dock,
        screen.fingerprint().unwrap(),
    )
    .unwrap();
    catalog.install_user_layout(ghost_rec.clone()).unwrap();
    let planned_ghost = catalog.plan_apply(&host, &screen, &ghost_rec.id).unwrap();
    let applied_ghost = LayoutCatalog::apply_to_host(&mut host, &planned_ghost).unwrap();
    assert_eq!(
        applied_ghost.skipped,
        vec![PanelId::parse("cmm.probe_plan").unwrap(), PanelId::parse("rpt.designer").unwrap()]
    );
    let vp = PanelId::parse(DEMO_PANEL_VIEWPORT).unwrap();
    assert!(host.open_panel_ids().contains(&vp), "LastViewport invariant must keep viz.viewport open");
}

// ------------------------------------------------------------------ Built-in protection & errors

#[test]
fn built_in_overwrite_and_unknown_layout_and_extreme_coords_fail_closed() {
    let catalog = LayoutCatalog::new_with_builtins().unwrap();
    let mut host = DockHost::new(1);
    host.register_demo_panels().unwrap();
    let screen = ScreenConfig::default_reference();

    // Cannot overwrite built-in role layout ID.
    let err = catalog
        .plan_save(
            &host,
            &screen,
            &LayoutName::parse("Hijack").unwrap(),
            Some(&LayoutId::parse(BUILTIN_LAYOUT_INSPECTOR).unwrap()),
        )
        .unwrap_err();
    assert!(matches!(err, LayoutError::ReservedBuiltInId(_)));

    // Unknown layout fails with UnknownLayout.
    let unknown = catalog.plan_apply(&host, &screen, &LayoutId::parse("no.such.layout").unwrap()).unwrap_err();
    assert_eq!(unknown.code(), "UnknownLayout");

    // Overflowing monitor rect (i32::MAX + width) fails closed.
    let overflow_mon = MonitorSpec::full(0, i32::MAX - 10, 0, 100, 100, 10_000);
    assert!(matches!(overflow_mon, Err(LayoutError::InvalidScreenConfig(_))));

    // Zero-dimension monitor fails closed.
    let zero_mon = MonitorSpec::full(0, 0, 0, 0, 768, 10_000);
    assert!(matches!(zero_mon, Err(LayoutError::InvalidScreenConfig(_))));
}
