//! Comprehensive acceptance & invariant tests for `VIZ.SHELL.PALETTE.KEYMAP` (`AC-1`..`AC-5`,
//! `REQ-001`..`REQ-005`, 3-OS matrix, `< 5 ms` perf budget, `schemas/keymap-1.json` validation,
//! `DockHost`/`AxTree` generated menu projection, and kiosk suppression).

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::schema::{Compiled, Hooks, RefLookup};
use fid_canon::{parse, CValue};
use fid_shell::{
    check_keymap_completeness, export_keymap_json, reserved_os_shortcut, AxRole, DockHost, GuiAction, GuiActionId,
    GuiActionRegistry, KeyAction, KeyChord, KeyCode, KeyModifiers, KeyScope, Keymap, KeymapError, KeymapOverride,
    KeymapOverrides, MenuBar, MessageId, PaletteCommandDef, PaletteIndex, PaletteScope, PanelId, Platform,
    StaticPreconditionEvaluator, BUILD_TIME_KEYMAP_JSON,
};
use fid_types::{CommandId, Digest, SideEffect};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

struct NoSchemaHooks;

impl Hooks for NoSchemaHooks {
    fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no quantities")))
    }
    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

fn manifest_200_bytes() -> Vec<u8> {
    fs::read(repo_root().join("fixtures/viz/palette/manifest-200.json")).expect("read manifest-200.json")
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("fid-shell-keymap-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir temp dir");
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

#[test]
fn ac1_manifest_200_and_built_in_gui_actions_pass_completeness_across_all_platforms() {
    let raw = manifest_200_bytes();
    let index = PaletteIndex::from_manifest_bytes_all_namespaces(&raw).expect("load manifest-200");
    assert_eq!(
        index.len(),
        161,
        "manifest-200.json has strictly 161 GUI-visible commands (39 hidden/non-gui excluded)"
    );

    let gui_actions = GuiActionRegistry::built_in_shell();
    assert_eq!(gui_actions.len(), 31, "built_in_shell must register all 9 shell + 22 viewport nav actions");

    // Verify all 21 fid-view::nav::NAV_KEYMAP actions + view.nav.toggle_projection are present in Viewport scope.
    let expected_nav = [
        ("view.nav.orbit_left", "ArrowLeft"),
        ("view.nav.orbit_right", "ArrowRight"),
        ("view.nav.orbit_up", "ArrowUp"),
        ("view.nav.orbit_down", "ArrowDown"),
        ("view.nav.pan_left", "Shift+ArrowLeft"),
        ("view.nav.pan_right", "Shift+ArrowRight"),
        ("view.nav.pan_up", "Shift+ArrowUp"),
        ("view.nav.pan_down", "Shift+ArrowDown"),
        ("view.nav.zoom_in", "Equal"),
        ("view.nav.zoom_out", "Minus"),
        ("view.nav.roll_left", "Alt+ArrowLeft"),
        ("view.nav.roll_right", "Alt+ArrowRight"),
        ("view.nav.std_front", "Numpad1"),
        ("view.nav.std_back", "Ctrl+Numpad1"),
        ("view.nav.std_right", "Numpad3"),
        ("view.nav.std_left", "Ctrl+Numpad3"),
        ("view.nav.std_top", "Numpad7"),
        ("view.nav.std_bottom", "Ctrl+Numpad7"),
        ("view.nav.std_isometric", "Numpad0"),
        ("view.nav.fit_all", "KeyF"),
        ("view.nav.zoom_selection", "Shift+KeyF"),
        ("view.nav.toggle_projection", "Numpad5"),
    ];
    for (id_str, chord_str) in expected_nav {
        let ga_id = GuiActionId::parse(id_str).unwrap();
        let ga = gui_actions.get(&ga_id).unwrap_or_else(|| panic!("missing built-in nav action {id_str}"));
        assert_eq!(ga.scope, KeyScope::Viewport, "{id_str} must live in Viewport scope");
        assert_eq!(ga.default_key, Some(KeyChord::parse(chord_str).unwrap()), "{id_str} chord mismatch");
    }

    // AC-1: Completeness audit passes with 0 findings across all 3 platforms.
    let audit = check_keymap_completeness(Some(&index), &gui_actions);
    assert!(audit.passed, "AC-1 completeness check failed: {:?}", audit.findings);
    assert_eq!(audit.commands_checked, 161);
    assert_eq!(audit.gui_actions_checked, 31);
    assert!(audit.findings.is_empty());

    for platform in Platform::ALL {
        let km = Keymap::build(platform, Some(&index), &gui_actions)
            .unwrap_or_else(|e| panic!("default keymap failed on {platform}: {e}"));

        // Non-GUI / hidden commands with x-ui.menu must never appear in the keymap or generated menu.
        assert!(!km.actions().contains_key(&KeyAction::parse("align.hidden_debug@1").unwrap()));
        assert!(!km.actions().contains_key(&KeyAction::parse("align.cli_dump@1").unwrap()));

        // Verify generated MenuBar merges "CMM" and "Cmm" under one `cmm` group and projects cleanly to AxTree.
        let bar = MenuBar::generate(Some(&index), &gui_actions, &km).expect("generate MenuBar");
        let cmm_groups: Vec<_> = bar.groups().iter().filter(|g| g.slug() == "cmm").collect();
        assert_eq!(cmm_groups.len(), 1, "CMM and Cmm must unify under one cmm group");
        assert_eq!(cmm_groups[0].label(), "CMM");
        assert_eq!(bar.total_items(), 159 + 30, "159 GUI commands with menu + 30 built-in actions with menu");

        // Verify DockHost AxTree projection has 0 duplicates, Menu role, and AccessKit keyboardShortcut.
        let mut host = DockHost::new(1);
        host.register_demo_panels().unwrap();
        host.set_generated_menu_bar(bar);
        let ax = host.build_ax_tree(Default::default(), None).expect("build AxTree with generated MenuBar");
        ax.assert_no_duplicates().expect("0 duplicate widget IDs in generated MenuBar AxTree");
        ax.verify_projection_parity().expect("inspection vs AccessKit parity");

        let view_menu = ax.get_str("shell.menu_bar/view").expect("View menu node");
        assert_eq!(view_menu.role, AxRole::Menu);

        let palette_item = ax.get_str("shell.menu_bar/view/shell.palette.open").expect("Command Palette menu item");
        assert_eq!(palette_item.role, AxRole::MenuItem);
        let expected_sc = if platform == Platform::MacOs { "Cmd+K" } else { "Ctrl+K" };
        assert_eq!(palette_item.attrs.keyboard_shortcut.as_deref(), Some(expected_sc));

        let ak_update = ax.to_accesskit_update();
        let ak_palette = ak_update
            .nodes
            .iter()
            .find(|(_, n)| n.author_id == "shell.menu_bar/view/shell.palette.open")
            .expect("AccessKit palette menu item");
        assert_eq!(ak_palette.1.keyboard_shortcut.as_deref(), Some(expected_sc));
        let CValue::Obj(ak_obj) = ak_palette.1.to_cvalue() else {
            panic!("AccessKitNode::to_cvalue must be object");
        };
        let Some(CValue::Obj(props)) = ak_obj.get("properties") else {
            panic!("AccessKitNode missing properties");
        };
        assert_eq!(props.get("keyboardShortcut"), Some(&CValue::Str(expected_sc.to_string())));
    }

    // Verify UX.COMP.CMD REQ-003/004: disabled commands stay present with side_effect and disabled_reason.
    let km = Keymap::build(Platform::Linux, Some(&index), &gui_actions).unwrap();
    let mut eval = StaticPreconditionEvaluator::new();
    let bf_cmd = CommandId::parse("align.run_bestfit@1").unwrap();
    eval.disable(bf_cmd.clone(), "align.requires_selection");
    let ui_text = fid_shell::CatalogUiText::bundled_english();
    let bar = MenuBar::generate_with_states(Some(&index), &gui_actions, &km, Some(&eval), Some(&ui_text)).unwrap();
    let align_group = bar.find_group("align").expect("Align menu group");
    let bf_item = align_group.items().iter().find(|it| it.command_id() == Some(&bf_cmd)).expect("Best-Fit item");
    assert!(!bf_item.enabled(), "disabled command must remain visible and marked disabled");
    assert!(bf_item.disabled_reason().is_some(), "disabled command must expose refusal text");
    assert_eq!(bf_item.side_effect(), Some(SideEffect::W2));
}

#[test]
fn ac2_unreachable_gui_action_and_unreachable_command_fail_completeness_naming_them() {
    let mut reg = GuiActionRegistry::built_in_shell();
    reg.register(GuiAction {
        id: GuiActionId::parse("shell.test.unreachable_orphan").unwrap(),
        title: MessageId::parse("action.shell.palette.open").unwrap(),
        scope: KeyScope::Global,
        palette: false,
        default_key: None,
        menu: None,
    })
    .unwrap();

    let audit = check_keymap_completeness(None, &reg);
    assert!(!audit.passed, "AC-2 must fail when a GUI action has palette: false and no binding");
    assert_eq!(audit.findings.len(), 1);
    assert_eq!(audit.findings[0].rule, "unreachable-gui-action");
    assert_eq!(audit.findings[0].action, "shell.test.unreachable_orphan");
    assert!(audit.format_human().contains("shell.test.unreachable_orphan"));

    // Also verify GUI-visible command with x-ui.palette = false and no shortcut fails naming the command.
    let unreachable_cmd = PaletteCommandDef {
        command: CommandId::parse("view.secret_tool@1").unwrap(),
        namespace: "view".to_string(),
        title_id: MessageId::parse("cmd.view.secret_tool.title").unwrap(),
        fallback_title: "Secret Tool".to_string(),
        description: "Test unreachable command".to_string(),
        class: SideEffect::R0,
        human_only: false,
        undo: "none".to_string(),
        exposure: vec!["gui".to_string()],
        lifecycle_state: "active".to_string(),
        replaced_by: None,
        preconditions: Vec::new(),
        params_schema: parse(br#"{"type":"object","x-ui":{"palette":false}}"#).unwrap(),
        required_params: Vec::new(),
        requires_form: false,
        synonyms: Vec::new(),
        aliases: Vec::new(),
        definition_digest: Digest::from_bytes([0x11; 32]),
    };
    let idx = PaletteIndex::from_commands(
        Digest::from_bytes([0x22; 32]),
        vec![unreachable_cmd],
        &PaletteScope::for_namespaces(["view"]),
    )
    .unwrap();
    let cmd_audit = check_keymap_completeness(Some(&idx), &GuiActionRegistry::built_in_shell());
    assert!(!cmd_audit.passed);
    assert!(cmd_audit.findings.iter().any(|f| f.rule == "unreachable-command" && f.action == "view.secret_tool@1"));
}

#[test]
fn ac3_conflict_ctrl_k_names_both_actions_and_keeps_keymap_unchanged() {
    let raw = manifest_200_bytes();
    let index = PaletteIndex::from_manifest_bytes_all_namespaces(&raw).unwrap();
    let gui_actions = GuiActionRegistry::built_in_shell();

    let conflict_bytes = fs::read(repo_root().join("fixtures/viz/palette/keymap-overrides-conflict.json")).unwrap();
    let conflict_overrides = KeymapOverrides::from_json_bytes(&conflict_bytes).expect("parse conflict fixture");

    // Windows & Linux: Primary+K resolves to Ctrl+K, colliding with view.fit_all@1 -> Ctrl+K.
    for platform in [Platform::Linux, Platform::Windows] {
        let before = Keymap::build(platform, Some(&index), &gui_actions).unwrap();
        let err = before.with_overrides(&conflict_overrides).expect_err("AC-3 must reject Ctrl+K conflict");
        assert_eq!(err.code(), "KeyConflict");
        let msg = err.to_string();
        assert!(msg.contains("shell.palette.open"), "KeyConflict must name palette open action: {msg}");
        assert!(msg.contains("view.fit_all@1"), "KeyConflict must name fit-view action: {msg}");
        match err {
            KeymapError::KeyConflict { existing_action, incoming_action, scope, .. } => {
                assert_eq!(existing_action, "shell.palette.open");
                assert_eq!(incoming_action, "view.fit_all@1");
                assert_eq!(scope, "global");
            }
            other => panic!("expected KeyConflict, got {other:?}"),
        }
        // Original keymap remains completely unchanged.
        assert_eq!(
            before.lookup(&KeyScope::Global, &KeyChord::parse("Ctrl+K").unwrap(), false),
            Some(&KeyAction::parse("shell.palette.open").unwrap())
        );
        assert_eq!(
            before.lookup(&KeyScope::Global, &KeyChord::parse("F").unwrap(), false),
            Some(&KeyAction::parse("view.fit_all@1").unwrap())
        );
    }

    // macOS: Primary+K resolves to Cmd+K (Meta+K); overriding view.fit_all@1 to Cmd+K or Primary+K conflicts.
    let mac_before = Keymap::build(Platform::MacOs, Some(&index), &gui_actions).unwrap();
    for chord_raw in ["Cmd+K", "Primary+K"] {
        let ov = KeymapOverrides::new(vec![KeymapOverride::rebind(
            KeyAction::parse("view.fit_all@1").unwrap(),
            KeyScope::Global,
            KeyChord::parse(chord_raw).unwrap(),
        )])
        .unwrap();
        let err = mac_before.with_overrides(&ov).expect_err("macOS Cmd+K/Primary+K must conflict");
        assert_eq!(err.code(), "KeyConflict");
        assert!(err.to_string().contains("shell.palette.open"));
        assert!(err.to_string().contains("view.fit_all@1"));
    }

    // Valid fixture applies cleanly across all 3 platforms and updates menu bar shortcut display.
    let valid_bytes = fs::read(repo_root().join("fixtures/viz/palette/keymap-overrides-valid.json")).unwrap();
    let valid_overrides = KeymapOverrides::from_json_bytes(&valid_bytes).expect("parse valid fixture");
    for platform in Platform::ALL {
        let base = Keymap::build(platform, Some(&index), &gui_actions).unwrap();
        let updated = base.with_overrides(&valid_overrides).expect("valid override applies cleanly");
        assert_eq!(
            updated.lookup(&KeyScope::Global, &KeyChord::parse("Ctrl+Shift+F").unwrap(), false),
            Some(&KeyAction::parse("view.fit_all@1").unwrap())
        );
        assert_eq!(updated.lookup(&KeyScope::Global, &KeyChord::parse("F").unwrap(), false), None);
        let bar = MenuBar::generate(Some(&index), &gui_actions, &updated).unwrap();
        let view_group = bar.find_group("view").unwrap();
        let fit_item =
            view_group.items().iter().find(|it| it.action() == &KeyAction::parse("view.fit_all@1").unwrap()).unwrap();
        assert_eq!(fit_item.shortcut(), Some("Ctrl+Shift+F"));
    }
}

#[test]
fn reserved_os_shortcuts_rejected_across_all_three_platforms_and_keymap_unchanged() {
    let raw = manifest_200_bytes();
    let index = PaletteIndex::from_manifest_bytes_all_namespaces(&raw).unwrap();
    let gui_actions = GuiActionRegistry::built_in_shell();

    let reserved_bytes = fs::read(repo_root().join("fixtures/viz/palette/keymap-overrides-reserved.json")).unwrap();
    let alt_f4_overrides = KeymapOverrides::from_json_bytes(&reserved_bytes).unwrap();
    for platform in [Platform::Windows, Platform::Linux] {
        let km = Keymap::build(platform, Some(&index), &gui_actions).unwrap();
        let err = km.with_overrides(&alt_f4_overrides).expect_err("Alt+F4 must be reserved");
        assert_eq!(err.code(), "ReservedKey");
        let msg = err.to_string();
        assert!(msg.contains(platform.as_str()));
        assert!(msg.contains("Alt+F4"));
        assert!(msg.contains("view.fit_all@1"));
    }

    let per_os_cases = [
        (Platform::Windows, &["Alt+F4", "Ctrl+Alt+Delete", "Ctrl+Shift+Escape", "Win+L", "Alt+Tab"][..]),
        (Platform::MacOs, &["Cmd+Q", "Cmd+H", "Cmd+M", "Cmd+Space", "Cmd+Tab", "Ctrl+Cmd+Q"][..]),
        (Platform::Linux, &["Alt+F4", "Ctrl+Alt+Delete", "Ctrl+Alt+Backspace", "Ctrl+Alt+L", "Super+L"][..]),
    ];
    for (platform, chords) in per_os_cases {
        let km = Keymap::build(platform, Some(&index), &gui_actions).unwrap();
        for &c in chords {
            let chord = KeyChord::parse(c).unwrap();
            assert!(reserved_os_shortcut(platform, chord).is_some(), "{c} must be reserved on {platform}");
            let ov = KeymapOverrides::new(vec![KeymapOverride::rebind(
                KeyAction::parse("view.fit_all@1").unwrap(),
                KeyScope::Global,
                chord,
            )])
            .unwrap();
            let err = km.with_overrides(&ov).expect_err("reserved shortcut must fail");
            assert_eq!(err.code(), "ReservedKey");
        }
    }
}

#[test]
fn transactional_overrides_atomic_swap_unbind_add_unknown_and_unreachable_guard() {
    let raw = manifest_200_bytes();
    let index = PaletteIndex::from_manifest_bytes_all_namespaces(&raw).unwrap();
    let mut gui_actions = GuiActionRegistry::built_in_shell();
    // Register a palette: false action with a single default binding.
    let hidden_act = GuiActionId::parse("shell.test.chord_only").unwrap();
    gui_actions
        .register(GuiAction {
            id: hidden_act.clone(),
            title: MessageId::parse("action.shell.palette.open").unwrap(),
            scope: KeyScope::Global,
            palette: false,
            default_key: Some(KeyChord::parse("Ctrl+Alt+J").unwrap()),
            menu: None,
        })
        .unwrap();

    let km = Keymap::build(Platform::Linux, Some(&index), &gui_actions).unwrap();

    // 1. Atomic swap between two default bindings succeeds with 0 false conflict.
    let swap = KeymapOverrides::new(vec![
        KeymapOverride::rebind(
            KeyAction::parse("align.run_bestfit@1").unwrap(),
            KeyScope::Global,
            KeyChord::parse("Ctrl+Shift+M").unwrap(),
        ),
        KeymapOverride::rebind(
            KeyAction::parse("project.mark_checkpoint@1").unwrap(),
            KeyScope::Global,
            KeyChord::parse("Ctrl+Shift+B").unwrap(),
        ),
    ])
    .unwrap();
    let swapped = km.with_overrides(&swap).expect("atomic swap must succeed");
    assert_eq!(
        swapped.lookup(&KeyScope::Global, &KeyChord::parse("Ctrl+Shift+M").unwrap(), false),
        Some(&KeyAction::parse("align.run_bestfit@1").unwrap())
    );
    assert_eq!(
        swapped.lookup(&KeyScope::Global, &KeyChord::parse("Ctrl+Shift+B").unwrap(), false),
        Some(&KeyAction::parse("project.mark_checkpoint@1").unwrap())
    );

    // 2. Intentional Unbind + Rebind reassigns Ctrl+K cleanly.
    let reassign = KeymapOverrides::new(vec![
        KeymapOverride::unbind(
            KeyAction::parse("shell.palette.open").unwrap(),
            KeyScope::Global,
            Some(KeyChord::parse("Ctrl+K").unwrap()),
        ),
        KeymapOverride::rebind(
            KeyAction::parse("view.fit_all@1").unwrap(),
            KeyScope::Global,
            KeyChord::parse("Ctrl+K").unwrap(),
        ),
    ])
    .unwrap();
    let reassigned = km.with_overrides(&reassign).expect("unbind+rebind must succeed");
    assert_eq!(
        reassigned.lookup(&KeyScope::Global, &KeyChord::parse("Ctrl+K").unwrap(), false),
        Some(&KeyAction::parse("view.fit_all@1").unwrap())
    );

    // 3. Add keeps existing binding and binds a secondary chord.
    let added = km
        .apply_override(KeymapOverride::add(
            KeyAction::parse("view.fit_all@1").unwrap(),
            KeyScope::Global,
            KeyChord::parse("Ctrl+Shift+F").unwrap(),
        ))
        .expect("add binding");
    assert_eq!(added.chords_for_in_scope(&KeyAction::parse("view.fit_all@1").unwrap(), &KeyScope::Global).len(), 2);

    // 4. UnknownAction rejected cleanly.
    let unknown = KeymapOverrides::new(vec![KeymapOverride::rebind(
        KeyAction::parse("ghost.missing_action").unwrap(),
        KeyScope::Global,
        KeyChord::parse("Ctrl+Shift+Z").unwrap(),
    )])
    .unwrap();
    let err = km.with_overrides(&unknown).expect_err("unknown action must fail");
    assert_eq!(err.code(), "UnknownAction");

    // 5. Unbinding sole binding of a palette: false action is refused (UnreachableAfterUnbind).
    let bad_unbind = KeymapOverrides::new(vec![KeymapOverride::unbind(
        KeyAction::GuiAction(hidden_act.clone()),
        KeyScope::Global,
        None,
    )])
    .unwrap();
    let err = km.with_overrides(&bad_unbind).expect_err("unbinding palette:false sole binding must fail");
    assert_eq!(err.code(), "UnreachableAfterUnbind");

    // 6. Rebinding palette: false action to a new valid chord succeeds (still 1 active binding).
    let ok_rebind = KeymapOverrides::new(vec![KeymapOverride::rebind(
        KeyAction::GuiAction(hidden_act),
        KeyScope::Global,
        KeyChord::parse("Ctrl+Alt+K").unwrap(),
    )])
    .unwrap();
    assert!(km.with_overrides(&ok_rebind).is_ok());

    // 7. Wire format round-trip keeps version as CValue::Num(1.0) and rejects bad payloads.
    let cval = swap.to_cvalue();
    let CValue::Obj(ref root) = cval else {
        panic!("expected object");
    };
    assert_eq!(root.get("version"), Some(&CValue::Num(1.0)), "version MUST be CValue::Num(1.0) for wire_form");
    assert_eq!(KeymapOverrides::from_cvalue(&cval).unwrap(), swap);

    assert!(KeymapOverrides::from_json_bytes(br#"{"version":2,"overrides":[]}"#).is_err());
    assert!(KeymapOverrides::from_json_bytes(
        br#"{"version":1,"overrides":[{"action":"view.fit_all@1","op":"rebind","scope":"global","chord":null}]}"#
    )
    .is_err());
    assert!(KeymapOverrides::from_json_bytes(
        br#"{"version":1,"overrides":[{"action":"view.fit_all@1","op":"rebind","scope":"global","chord":"Ctrl+Shift+F"},{"action":"view.fit_all@1","op":"rebind","scope":"global","chord":"Ctrl+Shift+F"}]}"#
    )
    .is_err());
}

#[test]
fn key_chord_normalization_and_invalid_chord_rejection() {
    assert_eq!(KeyChord::parse("KeyF").unwrap(), KeyChord::parse("F").unwrap());
    assert_eq!(KeyChord::parse("KeyF").unwrap().canonical_string(), "F");
    assert_eq!(KeyChord::parse("Digit1").unwrap().canonical_string(), "1");
    assert_eq!(KeyChord::parse("Control+Shift+KeyB").unwrap().canonical_string(), "Ctrl+Shift+B");
    assert_eq!(KeyChord::parse("CmdOrCtrl+k").unwrap().canonical_string(), "Primary+K");
    assert_eq!(KeyChord::parse("Mod+k").unwrap().canonical_string(), "Primary+K");
    assert_eq!(KeyChord::parse("Option+Left").unwrap().canonical_string(), "Alt+ArrowLeft");
    assert_eq!(KeyChord::parse("Esc").unwrap(), KeyChord::parse("Escape").unwrap());
    assert_eq!(KeyChord::parse("Return").unwrap(), KeyChord::parse("Enter").unwrap());
    assert_eq!(KeyChord::parse("Del").unwrap(), KeyChord::parse("Delete").unwrap());
    assert_eq!(KeyChord::parse("Primary+K").unwrap().display_for_platform(Platform::MacOs), "Cmd+K");
    assert_eq!(KeyChord::parse("Primary+K").unwrap().display_for_platform(Platform::Linux), "Ctrl+K");
    assert_eq!(KeyChord::parse("Primary+K").unwrap().display_for_platform(Platform::Windows), "Ctrl+K");
    assert_eq!(
        KeyChord::new(KeyModifiers::PRIMARY, KeyCode::K).resolve_for_platform(Platform::MacOs),
        KeyChord::new(KeyModifiers::META, KeyCode::K)
    );

    for bad in [
        "",
        "Ctrl",
        "Ctrl+Shift",
        "+K",
        "Ctrl+",
        "Ctrl++K",
        "Ctrl+Ctrl+K",
        "Control+Ctrl+K",
        "Primary+Ctrl+K",
        "Primary+Cmd+K",
        "Ctrl+ K",
        "Ctrl+\u{202E}K",
        "UnknownKey",
        &"A".repeat(65),
    ] {
        assert!(KeyChord::parse(bad).is_err(), "chord {bad:?} must be rejected");
    }
}

#[test]
fn kiosk_mode_suppresses_all_shortcut_lookups_and_scope_fallback_order() {
    let raw = manifest_200_bytes();
    let index = PaletteIndex::from_manifest_bytes_all_namespaces(&raw).unwrap();
    let gui_actions = GuiActionRegistry::built_in_shell();
    let base = Keymap::build(Platform::Linux, Some(&index), &gui_actions).unwrap();

    // Add a NamedPanel override on viz.tree for `F` and a Panel override for `G`.
    let tree_panel = PanelId::parse("viz.tree").unwrap();
    let scoped = base
        .with_overrides(
            &KeymapOverrides::new(vec![
                KeymapOverride::add(
                    KeyAction::parse("shell.panel.focus_tree").unwrap(),
                    KeyScope::NamedPanel(tree_panel.clone()),
                    KeyChord::parse("F").unwrap(),
                ),
                KeymapOverride::add(
                    KeyAction::parse("shell.dock.focus_next_panel").unwrap(),
                    KeyScope::Panel,
                    KeyChord::parse("G").unwrap(),
                ),
            ])
            .unwrap(),
        )
        .unwrap();

    // Viewport `F` resolves to `view.nav.fit_all` (Viewport overrides Global `view.fit_all@1`).
    assert_eq!(
        scoped.lookup(&KeyScope::Viewport, &KeyChord::parse("F").unwrap(), false),
        Some(&KeyAction::parse("view.nav.fit_all").unwrap())
    );
    // Global `F` resolves to `view.fit_all@1`.
    assert_eq!(
        scoped.lookup(&KeyScope::Global, &KeyChord::parse("F").unwrap(), false),
        Some(&KeyAction::parse("view.fit_all@1").unwrap())
    );
    // NamedPanel(viz.tree) `F` resolves to NamedPanel binding; `G` falls back to Panel; `Ctrl+K` falls back to Global.
    assert_eq!(
        scoped.lookup(&KeyScope::NamedPanel(tree_panel.clone()), &KeyChord::parse("F").unwrap(), false),
        Some(&KeyAction::parse("shell.panel.focus_tree").unwrap())
    );
    assert_eq!(
        scoped.lookup(&KeyScope::NamedPanel(tree_panel.clone()), &KeyChord::parse("G").unwrap(), false),
        Some(&KeyAction::parse("shell.dock.focus_next_panel").unwrap())
    );
    assert_eq!(
        scoped.lookup(&KeyScope::NamedPanel(tree_panel.clone()), &KeyChord::parse("Ctrl+K").unwrap(), false),
        Some(&KeyAction::parse("shell.palette.open").unwrap())
    );

    // Kiosk mode suppresses ALL scopes unconditionally (REQ-VIZ.KIOSK.SESSION-003).
    for scope in [KeyScope::Global, KeyScope::Panel, KeyScope::Viewport, KeyScope::NamedPanel(tree_panel)] {
        for chord_raw in ["Ctrl+K", "F", "G", "F11", "Tab", "ArrowLeft"] {
            assert_eq!(
                scoped.lookup(&scope, &KeyChord::parse(chord_raw).unwrap(), true),
                None,
                "kiosk mode must suppress {chord_raw} in {scope}"
            );
        }
    }
}

#[test]
fn ac5_keymap_json_build_time_runtime_cli_parity_and_schema_validation() {
    let root = repo_root();
    let schema_bytes = fs::read(root.join("schemas/keymap-1.json")).expect("read schemas/keymap-1.json");
    let schema_val = parse(&schema_bytes).expect("parse schemas/keymap-1.json");
    let compiled = Compiled::compile(&schema_val).expect("compile schemas/keymap-1.json via Draft 2020-12 validator");

    let gui_actions = GuiActionRegistry::built_in_shell();

    // 1. Build-time OUT_DIR/keymap.json equals runtime built-in export byte-for-byte across ALL 3 platforms (D0).
    for platform in Platform::ALL {
        let km = Keymap::build(platform, None, &gui_actions).unwrap();
        let runtime_bytes = km.export_keymap_json().expect("export runtime built-in keymap.json");
        assert_eq!(
            BUILD_TIME_KEYMAP_JSON.as_bytes(),
            runtime_bytes.as_slice(),
            "build.rs OUT_DIR/keymap.json must match runtime export byte-for-byte on {platform}"
        );
    }

    // 2. Full manifest-200 + built-in export validates cleanly against schemas/keymap-1.json.
    let raw = manifest_200_bytes();
    let index = PaletteIndex::from_manifest_bytes_all_namespaces(&raw).unwrap();
    let full_bytes = export_keymap_json(Some(&index), &gui_actions).expect("export full keymap.json");

    for (label, bytes, expected_count) in [
        ("BUILD_TIME_KEYMAP_JSON", BUILD_TIME_KEYMAP_JSON.as_bytes(), 31usize),
        ("manifest-200 + built-in keymap.json", full_bytes.as_slice(), 161 + 31),
    ] {
        let val = parse(bytes).expect("parse exported keymap.json");
        if let Err(err) = compiled.evaluate(&val, &NoSchemaHooks) {
            panic!(
                "{label} failed schemas/keymap-1.json validation: {} at {} ({})",
                err.keyword, err.pointer, err.message
            );
        }
        let CValue::Obj(obj) = val else {
            panic!("keymap.json root must be object");
        };
        assert_eq!(obj.get("format"), Some(&CValue::Str("fid.keymap".to_string())));
        assert_eq!(obj.get("version"), Some(&CValue::Num(1.0)));
        let Some(CValue::Arr(actions)) = obj.get("actions") else {
            panic!("missing actions array");
        };
        assert_eq!(actions.len(), expected_count);
        // Verify strict ascending ID order and distinct IDs.
        let mut prev_id: Option<&str> = None;
        let mut seen = BTreeSet::new();
        for a in actions {
            let CValue::Obj(ao) = a else {
                panic!("action must be object");
            };
            let Some(CValue::Str(id)) = ao.get("id") else {
                panic!("action missing id");
            };
            if let Some(prev) = prev_id {
                assert!(prev.as_bytes() < id.as_bytes(), "actions must be sorted strictly ascending: {prev} >= {id}");
            }
            assert!(seen.insert(id.clone()));
            prev_id = Some(id.as_str());
        }
    }

    // 3. CLI `fid-shell-export keymap` matches both built-in and manifest exports byte-for-byte.
    let tmp = TempDirGuard::new("ac5-cli");
    let export_bin = env!("CARGO_BIN_EXE_fid-shell-export");

    let out_builtin = tmp.path().join("builtin-keymap.json");
    let st1 = Command::new(export_bin)
        .args(["keymap"])
        .arg(&out_builtin)
        .stdin(Stdio::null())
        .status()
        .expect("run fid-shell-export keymap (built-in)");
    assert!(st1.success());
    assert_eq!(fs::read(&out_builtin).unwrap(), BUILD_TIME_KEYMAP_JSON.as_bytes());

    let out_full = tmp.path().join("full-keymap.json");
    let st2 = Command::new(export_bin)
        .args(["keymap"])
        .arg(&out_full)
        .args(["--manifest"])
        .arg(root.join("fixtures/viz/palette/manifest-200.json"))
        .stdin(Stdio::null())
        .status()
        .expect("run fid-shell-export keymap (--manifest)");
    assert!(st2.success());
    assert_eq!(fs::read(&out_full).unwrap(), full_bytes);

    // 4. Negative schema validation cases against schemas/keymap-1.json.
    for (name, bad_json) in [
        ("wrong format", r#"{"actions":[],"format":"fid.wrong","version":1}"#),
        ("wrong version", r#"{"actions":[],"format":"fid.keymap","version":2}"#),
        ("extra top-level key", r#"{"actions":[],"extra":1,"format":"fid.keymap","version":1}"#),
        (
            "invalid action id",
            r#"{"actions":[{"default_key":"F","id":"BadAction","kind":"gui_action","menu":null,"palette":true,"scope":"global","title":"action.bad.id"}],"format":"fid.keymap","version":1}"#,
        ),
        (
            "invalid scope",
            r#"{"actions":[{"default_key":"F","id":"shell.ok","kind":"gui_action","menu":null,"palette":true,"scope":"invalid_scope","title":"action.shell.ok"}],"format":"fid.keymap","version":1}"#,
        ),
        (
            "invalid key chord whitespace",
            r#"{"actions":[{"default_key":"Ctrl + K","id":"shell.ok","kind":"gui_action","menu":null,"palette":true,"scope":"global","title":"action.shell.ok"}],"format":"fid.keymap","version":1}"#,
        ),
        (
            "empty menu array",
            r#"{"actions":[{"default_key":"F","id":"shell.ok","kind":"gui_action","menu":[],"palette":true,"scope":"global","title":"action.shell.ok"}],"format":"fid.keymap","version":1}"#,
        ),
    ] {
        let val = parse(bad_json.as_bytes()).unwrap();
        assert!(compiled.evaluate(&val, &NoSchemaHooks).is_err(), "expected schema rejection for {name}");
    }
}

#[test]
fn keymap_build_meets_under_5ms_performance_budget() {
    let raw = manifest_200_bytes();
    let index = PaletteIndex::from_manifest_bytes_all_namespaces(&raw).unwrap();
    let gui_actions = GuiActionRegistry::built_in_shell();
    let valid_bytes = fs::read(repo_root().join("fixtures/viz/palette/keymap-overrides-valid.json")).unwrap();
    let overrides = KeymapOverrides::from_json_bytes(&valid_bytes).unwrap();

    // Warm up once, then collect 15 samples and assert median well under 5 ms (`NODE.md` Design budget).
    let _ = Keymap::build(Platform::Linux, Some(&index), &gui_actions).unwrap().with_overrides(&overrides).unwrap();
    let mut times_us = Vec::with_capacity(15);
    for _ in 0..15 {
        let start = Instant::now();
        let km = Keymap::build(Platform::Linux, Some(&index), &gui_actions).unwrap();
        let active = km.with_overrides(&overrides).unwrap();
        let _bar = MenuBar::generate(Some(&index), &gui_actions, &active).unwrap();
        times_us.push(start.elapsed().as_micros());
    }
    times_us.sort_unstable();
    let median_us = times_us[times_us.len() / 2];
    let budget_us: u128 = if cfg!(debug_assertions) { 50_000 } else { 5_000 };
    assert!(
        median_us < budget_us,
        "keymap build + override + menu generation median {median_us} us exceeded budget {budget_us} us (samples={times_us:?})"
    );
    // Keep unused import lint clean when BTreeMap is used in assertions below.
    let _check: BTreeMap<&str, u128> = BTreeMap::from([("median_us", median_us)]);
    assert!(_check["median_us"] < budget_us);
}

#[test]
fn completeness_catches_cross_os_primary_q_reserved_and_matches_live_fid_view_nav_keymap() {
    // 1. Cross-OS check: `Primary+Q` resolves to `Cmd+Q` on macOS (reserved!) even when running on Linux.
    let mut bad_reg = GuiActionRegistry::built_in_shell();
    bad_reg
        .register(GuiAction {
            id: GuiActionId::parse("shell.test.bad_quit").unwrap(),
            title: MessageId::parse("action.shell.palette.open").unwrap(),
            scope: KeyScope::Global,
            palette: true,
            default_key: Some(KeyChord::parse("Primary+Q").unwrap()),
            menu: None,
        })
        .unwrap();
    let audit = check_keymap_completeness(None, &bad_reg);
    assert!(!audit.passed, "Primary+Q must fail cross-OS completeness on macOS");
    assert!(audit
        .findings
        .iter()
        .any(|f| f.rule == "default-reserved-key" && f.action == "shell.test.bad_quit" && f.detail.contains("macos")));

    // 2. Live source parity against `crates/fid-view/src/nav.rs` `NAV_KEYMAP` (21 entries).
    let nav_src = fs::read_to_string(repo_root().join("crates/fid-view/src/nav.rs")).expect("read fid-view nav.rs");
    let (_, after_decl) = nav_src.split_once("pub const NAV_KEYMAP").expect("find NAV_KEYMAP in nav.rs");
    let (body, _) = after_decl.split_once("];").expect("find end of NAV_KEYMAP");
    let mut parsed_pairs: Vec<(String, String)> = Vec::new();
    let mut cursor = body;
    while let Some((_, rest)) = cursor.split_once("palette_id: \"") {
        let (pid, after_pid) = rest.split_once('"').expect("closing quote for palette_id");
        let (_, after_kc) = after_pid.split_once("key_chord: \"").expect("key_chord field");
        let (kc, tail) = after_kc.split_once('"').expect("closing quote for key_chord");
        parsed_pairs.push((pid.to_string(), kc.to_string()));
        cursor = tail;
    }
    assert_eq!(parsed_pairs.len(), 21, "expected all 21 NAV_KEYMAP entries in crates/fid-view/src/nav.rs");

    let reg = GuiActionRegistry::built_in_shell();
    for (pid, kc) in parsed_pairs {
        let ga_id = GuiActionId::parse(&pid).expect("valid nav GuiActionId");
        let ga = reg.get(&ga_id).unwrap_or_else(|| panic!("GuiActionRegistry::built_in_shell missing {pid}"));
        assert_eq!(ga.scope, KeyScope::Viewport, "{pid} must be in Viewport scope");
        assert_eq!(
            ga.default_key,
            Some(KeyChord::parse(&kc).expect("parse NAV_KEYMAP chord")),
            "chord drift for {pid} vs crates/fid-view/src/nav.rs"
        );
    }
}

fn synthetic_gui_command(id: &str, menu: Option<&[&str]>, shortcut: Option<&str>) -> PaletteCommandDef {
    let mut xui = BTreeMap::new();
    if let Some(segs) = menu {
        xui.insert("menu".to_string(), CValue::Arr(segs.iter().map(|s| CValue::Str((*s).to_string())).collect()));
    }
    if let Some(sc) = shortcut {
        xui.insert("shortcut".to_string(), CValue::Str(sc.to_string()));
    }
    let mut schema = BTreeMap::new();
    schema.insert("type".to_string(), CValue::Str("object".to_string()));
    if !xui.is_empty() {
        schema.insert("x-ui".to_string(), CValue::Obj(xui));
    }
    let cid = CommandId::parse(id).expect("valid synthetic CommandId");
    let ns = cid.name().split_once('.').map(|(n, _)| n).unwrap_or("view").to_string();
    PaletteCommandDef {
        command: cid,
        namespace: ns,
        title_id: MessageId::parse("action.shell.palette.open").unwrap(),
        fallback_title: id.to_string(),
        description: "synthetic command".to_string(),
        class: SideEffect::R0,
        human_only: false,
        undo: "none".to_string(),
        exposure: vec!["gui".to_string()],
        lifecycle_state: "active".to_string(),
        replaced_by: None,
        preconditions: Vec::new(),
        params_schema: CValue::Obj(schema),
        required_params: Vec::new(),
        requires_form: false,
        synonyms: Vec::new(),
        aliases: Vec::new(),
        definition_digest: Digest::from_bytes([0x33; 32]),
    }
}

#[test]
fn wave2_apply_override_compacts_sequential_rebinds_and_self_rebind_idempotence() {
    let raw = manifest_200_bytes();
    let index = PaletteIndex::from_manifest_bytes_all_namespaces(&raw).unwrap();
    let gui_actions = GuiActionRegistry::built_in_shell();
    let base = Keymap::build(Platform::Linux, Some(&index), &gui_actions).unwrap();

    let act = KeyAction::parse("shell.focus_mode.toggle").unwrap();
    let k1 = KeyChord::parse("Ctrl+Shift+F7").unwrap();
    let k2 = KeyChord::parse("Ctrl+Shift+F8").unwrap();

    // Sequential A->K1 -> A->K2 -> A->K1 succeeds with len == 1 (no dead entries, no false duplicate).
    let km1 = base.apply_override(KeymapOverride::rebind(act.clone(), KeyScope::Global, k1)).unwrap();
    assert_eq!(km1.applied_overrides().overrides.len(), 1);
    assert_eq!(km1.lookup(&KeyScope::Global, &k1, false), Some(&act));

    let km2 = km1.apply_override(KeymapOverride::rebind(act.clone(), KeyScope::Global, k2)).unwrap();
    assert_eq!(km2.applied_overrides().overrides.len(), 1, "superseded rebind must be compacted");
    assert_eq!(km2.lookup(&KeyScope::Global, &k2, false), Some(&act));
    assert_eq!(km2.lookup(&KeyScope::Global, &k1, false), None);

    let km3 = km2.apply_override(KeymapOverride::rebind(act.clone(), KeyScope::Global, k1)).unwrap();
    assert_eq!(km3.applied_overrides().overrides.len(), 1);
    assert_eq!(km3.lookup(&KeyScope::Global, &k1, false), Some(&act));

    // Self-rebind idempotence A->K1 -> A->K1 succeeds with len == 1.
    let km4 = km3.apply_override(KeymapOverride::rebind(act.clone(), KeyScope::Global, k1)).unwrap();
    assert_eq!(km4.applied_overrides().overrides.len(), 1);
    assert_eq!(km4.lookup(&KeyScope::Global, &k1, false), Some(&act));

    // Add -> Unbind(Some) -> Add compaction leaves len == 1.
    let add1 = base.apply_override(KeymapOverride::add(act.clone(), KeyScope::Global, k1)).unwrap();
    let add_dup = add1.apply_override(KeymapOverride::add(act.clone(), KeyScope::Global, k1)).unwrap();
    assert_eq!(add_dup.applied_overrides().overrides.len(), 1);
    let unb = add_dup.apply_override(KeymapOverride::unbind(act.clone(), KeyScope::Global, Some(k1))).unwrap();
    assert_eq!(unb.applied_overrides().overrides.len(), 1);
    let readd = unb.apply_override(KeymapOverride::add(act.clone(), KeyScope::Global, k1)).unwrap();
    assert_eq!(readd.applied_overrides().overrides.len(), 1);
    assert_eq!(readd.lookup(&KeyScope::Global, &k1, false), Some(&act));

    // Unbind(None) drops prior entries for (act, scope).
    let unb_all = km4.apply_override(KeymapOverride::unbind(act, KeyScope::Global, None)).unwrap();
    assert_eq!(unb_all.applied_overrides().overrides.len(), 1);
}

#[test]
fn wave2_long_130b_and_140b_command_ids_project_to_ax_tree_without_duplicate_widget_ids() {
    let long_name_128 = format!("v.{}", "a".repeat(126));
    assert_eq!(long_name_128.len(), 128);
    let id1 = format!("{long_name_128}@1"); // 130 bytes
    let id2 = format!("{long_name_128}@2"); // 130 bytes
    let long_name_134 = format!("v.{}", "b".repeat(132));
    let id3 = format!("{long_name_134}@12345"); // 140 bytes (max schema length)
    let id4 = format!("{long_name_134}@12346"); // 140 bytes
    assert_eq!(id1.len(), 130);
    assert_eq!(id3.len(), 140);

    let cmds = vec![
        synthetic_gui_command(&id1, Some(&["View", "Long Cmd V1"]), None),
        synthetic_gui_command(&id2, Some(&["View", "Long Cmd V2"]), None),
        synthetic_gui_command(&id3, Some(&["View", "Max Cmd V1"]), None),
        synthetic_gui_command(&id4, Some(&["View", "Max Cmd V2"]), None),
    ];
    let idx = PaletteIndex::from_commands(Digest::from_bytes([0x44; 32]), cmds, &PaletteScope::for_namespaces(["v"]))
        .unwrap();
    let gui = GuiActionRegistry::new();
    let km = Keymap::build(Platform::Linux, Some(&idx), &gui).expect("130B & 140B CommandIds must build");
    let bar = MenuBar::generate(Some(&idx), &gui, &km).expect("generate MenuBar");

    let mut host = DockHost::new(1);
    host.register_demo_panels().unwrap();
    host.set_generated_menu_bar(bar);
    let ax = host.build_ax_tree(Default::default(), None).expect("build AxTree");
    ax.assert_no_duplicates().expect("0 DuplicateWidgetId for 130B/140B CommandIds");
    ax.verify_projection_parity().expect("inspection vs AccessKit parity");

    // Verify 140B exported keymap.json validates against schemas/keymap-1.json.
    let schema_bytes = fs::read(repo_root().join("schemas/keymap-1.json")).unwrap();
    let compiled = Compiled::compile(&parse(&schema_bytes).unwrap()).unwrap();
    let exported = export_keymap_json(Some(&idx), &gui).expect("140B export succeeds");
    compiled.evaluate(&parse(&exported).unwrap(), &NoSchemaHooks).expect("140B keymap.json must validate");
}

#[test]
fn wave2_distinct_long_unicode_and_punctuation_menu_paths_never_falsely_collide_or_merge() {
    let long_a = format!("{}1", "a".repeat(48)); // 49 chars
    let long_b = format!("{}2", "a".repeat(48)); // 49 chars
    let max_a = format!("{}1", "z".repeat(63)); // 64 chars
    let max_b = format!("{}2", "z".repeat(63)); // 64 chars

    let cmds = vec![
        synthetic_gui_command("v.long_leaf_1@1", Some(&["View", &long_a]), None),
        synthetic_gui_command("v.long_leaf_2@1", Some(&["View", &long_b]), None),
        synthetic_gui_command("v.long_grp_1@1", Some(&[&long_a, "Leaf"]), None),
        synthetic_gui_command("v.long_grp_2@1", Some(&[&long_b, "Leaf"]), None),
        synthetic_gui_command("v.max_grp_1@1", Some(&[&max_a, "Leaf"]), None),
        synthetic_gui_command("v.max_grp_2@1", Some(&[&max_b, "Leaf"]), None),
        synthetic_gui_command("v.jp_zoom@1", Some(&["表示", "ズーム"]), None),
        synthetic_gui_command("v.jp_rotate@1", Some(&["表示", "回転"]), None),
        synthetic_gui_command("v.jp_sub_a@1", Some(&["表示", "ズーム", "拡大"]), None),
        synthetic_gui_command("v.jp_sub_b@1", Some(&["表示", "回転", "左"]), None),
        synthetic_gui_command("v.punct_slash@1", Some(&["View", "A/B"]), None),
        synthetic_gui_command("v.punct_under@1", Some(&["View", "A_B"]), None),
        synthetic_gui_command("v.grp_slash@1", Some(&["View", "A/B", "Item 1"]), None),
        synthetic_gui_command("v.grp_under@1", Some(&["View", "A_B", "Item 2"]), None),
        synthetic_gui_command("v.grp_dot@1", Some(&[".", "Dot"]), None),
        synthetic_gui_command("v.grp_dotdot@1", Some(&["..", "DotDot"]), None),
        synthetic_gui_command("v.grp_word@1", Some(&["Group", "Plain"]), None),
        synthetic_gui_command("v.cmm_upper@1", Some(&["CMM", "Home"]), None),
        synthetic_gui_command("v.cmm_mixed@1", Some(&["Cmm", "Probe"]), None),
    ];
    let idx = PaletteIndex::from_commands(Digest::from_bytes([0x55; 32]), cmds, &PaletteScope::for_namespaces(["v"]))
        .unwrap();
    let gui = GuiActionRegistry::new();

    let km = Keymap::build(Platform::Linux, Some(&idx), &gui).expect("all distinct MenuPaths must succeed");
    let bar = MenuBar::generate(Some(&idx), &gui, &km).expect("MenuBar::generate must succeed");
    assert_eq!(bar.total_items(), 19);

    // "CMM" and "Cmm" still merge into one canonical `"cmm"` group with 2 items.
    let cmm = bar.find_group("cmm").expect("cmm group");
    assert_eq!(cmm.items().len(), 2);

    // "View" subgroups "A/B" and "A_B" must remain 2 distinct subgroups (never silently merged).
    let view = bar.find_group("view").expect("view group");
    assert_eq!(view.subgroups().len(), 2, "A/B and A_B subgroups must stay distinct");

    // Project full MenuBar into DockHost AxTree with 0 DuplicateWidgetId!
    let mut host = DockHost::new(1);
    host.register_demo_panels().unwrap();
    host.set_generated_menu_bar(bar);
    let ax = host.build_ax_tree(Default::default(), None).expect("build AxTree");
    ax.assert_no_duplicates().expect("0 DuplicateWidgetId for Unicode/punct/49-64 char groups");
    ax.verify_projection_parity().expect("projection parity");

    // Case-insensitive duplicates (e.g. ["CMM", "Home"] vs ["cmm", "home"]) still rejected.
    let dup_cmds = vec![
        synthetic_gui_command("v.dup_a@1", Some(&["CMM", "Home"]), None),
        synthetic_gui_command("v.dup_b@1", Some(&["cmm", "home"]), None),
    ];
    let dup_idx =
        PaletteIndex::from_commands(Digest::from_bytes([0x56; 32]), dup_cmds, &PaletteScope::for_namespaces(["v"]))
            .unwrap();
    let err = Keymap::build(Platform::Linux, Some(&dup_idx), &gui).expect_err("case-folded duplicate must fail");
    assert_eq!(err.code(), "DuplicateMenuPath");
}

#[test]
fn wave2_export_3os_validation_conflicting_primary_chords_and_141b_command_id_rejection() {
    // 1. NEW #5: export_keymap_json rejects macOS-reserved Primary+Q.
    let mut reg_q = GuiActionRegistry::new();
    reg_q
        .register(GuiAction {
            id: GuiActionId::parse("shell.test.quit").unwrap(),
            title: MessageId::parse("action.shell.palette.open").unwrap(),
            scope: KeyScope::Global,
            palette: true,
            default_key: Some(KeyChord::parse("Primary+Q").unwrap()),
            menu: None,
        })
        .unwrap();
    let err_q = export_keymap_json(None, &reg_q).expect_err("export_keymap_json must reject macOS Primary+Q");
    assert_eq!(err_q.code(), "ReservedKey");
    assert!(err_q.to_string().contains("macos"));

    // 2. NEW #5: export_keymap_json rejects macOS-conflicting Primary+X + Meta+X.
    let mut reg_conflict = GuiActionRegistry::new();
    reg_conflict
        .register(GuiAction {
            id: GuiActionId::parse("shell.test.prim_x").unwrap(),
            title: MessageId::parse("action.shell.palette.open").unwrap(),
            scope: KeyScope::Global,
            palette: true,
            default_key: Some(KeyChord::parse("Primary+X").unwrap()),
            menu: None,
        })
        .unwrap();
    reg_conflict
        .register(GuiAction {
            id: GuiActionId::parse("shell.test.meta_x").unwrap(),
            title: MessageId::parse("action.shell.palette.open").unwrap(),
            scope: KeyScope::Global,
            palette: true,
            default_key: Some(KeyChord::parse("Meta+X").unwrap()),
            menu: None,
        })
        .unwrap();
    let err_c = export_keymap_json(None, &reg_conflict).expect_err("export must reject macOS Primary+X vs Meta+X");
    assert_eq!(err_c.code(), "KeyConflict");
    assert!(err_c.to_string().contains("macos"));

    // 3. NEW #6: KeyChord::try_new rejects Primary+(Ctrl|Meta); KeyChord::new bypass rejected everywhere.
    assert!(KeyChord::try_new(KeyModifiers::PRIMARY.union(KeyModifiers::CTRL), KeyCode::K).is_err());
    assert!(KeyChord::try_new(KeyModifiers::PRIMARY.union(KeyModifiers::META), KeyCode::K).is_err());
    assert!(KeyChord::try_new(KeyModifiers::PRIMARY.union(KeyModifiers::SHIFT), KeyCode::K).is_ok());

    let bad_chord = KeyChord::new(KeyModifiers::PRIMARY.union(KeyModifiers::CTRL), KeyCode::K);
    assert!(bad_chord.modifiers().has_conflicting_primary());

    let mut reg_bad_chord = GuiActionRegistry::new();
    reg_bad_chord
        .register(GuiAction {
            id: GuiActionId::parse("shell.test.bad_primary").unwrap(),
            title: MessageId::parse("action.shell.palette.open").unwrap(),
            scope: KeyScope::Global,
            palette: true,
            default_key: Some(bad_chord),
            menu: None,
        })
        .unwrap();
    assert_eq!(Keymap::build(Platform::Linux, None, &reg_bad_chord).unwrap_err().code(), "InvalidKeyChord");
    assert_eq!(export_keymap_json(None, &reg_bad_chord).unwrap_err().code(), "InvalidKeyChord");
    let bad_audit = check_keymap_completeness(None, &reg_bad_chord);
    assert!(!bad_audit.passed);
    assert!(bad_audit.findings.iter().any(|f| f.rule == "invalid-key-chord" && f.action == "shell.test.bad_primary"));

    // Also rejected in with_overrides / apply_override.
    let base = Keymap::build(Platform::Linux, None, &GuiActionRegistry::built_in_shell()).unwrap();
    let bad_ov =
        KeymapOverride::rebind(KeyAction::parse("shell.focus_mode.toggle").unwrap(), KeyScope::Global, bad_chord);
    assert_eq!(base.apply_override(bad_ov).unwrap_err().code(), "InvalidKeyChord");

    // 4. NEW #7: 141-byte CommandId rejected by Keymap::build, export_keymap_json, and check_keymap_completeness.
    let id_141 = format!("v.{}@12345", "x".repeat(133));
    assert_eq!(id_141.len(), 141);
    let idx_141 = PaletteIndex::from_commands(
        Digest::from_bytes([0x66; 32]),
        vec![synthetic_gui_command(&id_141, None, None)],
        &PaletteScope::for_namespaces(["v"]),
    )
    .unwrap();
    assert_eq!(
        Keymap::build(Platform::Linux, Some(&idx_141), &GuiActionRegistry::new()).unwrap_err().code(),
        "InvalidActionId"
    );
    assert_eq!(export_keymap_json(Some(&idx_141), &GuiActionRegistry::new()).unwrap_err().code(), "InvalidActionId");
    let audit_141 = check_keymap_completeness(Some(&idx_141), &GuiActionRegistry::new());
    assert!(!audit_141.passed);
    assert!(audit_141.findings.iter().any(|f| f.rule == "invalid-action-id" && f.action == id_141));
}

#[test]
fn wave2_unbind_allows_os_reserved_chord_override_order_updates_and_secret_shortcut_redacted() {
    let raw = manifest_200_bytes();
    let index = PaletteIndex::from_manifest_bytes_all_namespaces(&raw).unwrap();
    let gui = GuiActionRegistry::built_in_shell();

    // Reviewer Minor #5a: Unbind with Alt+F4 is allowed on Linux & Windows (never binds a reserved key).
    let act_a = KeyAction::parse("view.fit_all@1").unwrap();
    let act_b = KeyAction::parse("shell.focus_mode.toggle").unwrap();
    let unbind_alt_f4 = KeymapOverrides::new(vec![KeymapOverride::unbind(
        act_a.clone(),
        KeyScope::Global,
        Some(KeyChord::parse("Alt+F4").unwrap()),
    )])
    .unwrap();
    for platform in [Platform::Windows, Platform::Linux, Platform::MacOs] {
        let base = Keymap::build(platform, Some(&index), &gui).unwrap();
        assert!(base.with_overrides(&unbind_alt_f4).is_ok(), "Unbind(Alt+F4) must succeed on {platform}");
    }

    // Reviewer Minor #5b: override_order uses .insert so later Rebind of A after B reports B as existing_action and A as incoming_action.
    let base = Keymap::build(Platform::Linux, Some(&index), &gui).unwrap();
    let k1 = KeyChord::parse("Ctrl+Shift+F9").unwrap();
    let seq = KeymapOverrides::new(vec![
        KeymapOverride::add(act_a.clone(), KeyScope::Global, k1),
        KeymapOverride::unbind(act_a.clone(), KeyScope::Global, Some(k1)),
        KeymapOverride::rebind(act_b.clone(), KeyScope::Global, k1),
        KeymapOverride::rebind(act_a.clone(), KeyScope::Global, k1),
    ])
    .unwrap();
    match base.with_overrides(&seq).expect_err("must conflict") {
        KeymapError::KeyConflict { existing_action, incoming_action, .. } => {
            assert_eq!(existing_action, act_b.as_str(), "B was bound at idx=2 before A re-entered at idx=3");
            assert_eq!(incoming_action, act_a.as_str(), "A re-entered at idx=3 and is the incoming conflict");
        }
        other => panic!("expected KeyConflict, got {other:?}"),
    }

    // Reviewer Minor #6b: secret node suppresses keyboard_shortcut in inspection JSON & InspectionTree.
    let mut builder = fid_shell::AxTreeBuilder::new("Test Window", fid_shell::AxBounds::ZERO);
    let root = builder.root_id().clone();
    let mut secret_spec = fid_shell::AxNodeSpec::new("viz.secret_item", AxRole::MenuItem, "Secret");
    secret_spec.attrs.secret = true;
    secret_spec.attrs.keyboard_shortcut = Some("Ctrl+Alt+S".to_string());
    let _ = builder.add_node(&root, secret_spec).unwrap();
    let ax = builder.finish(None, None).unwrap();

    let insp = ax.to_inspection_tree(fid_shell::InspectionOptions::default());
    let insp_node = insp.nodes.iter().find(|n| n.id.as_str() == "viz.secret_item").unwrap();
    assert_eq!(insp_node.attrs.keyboard_shortcut, None, "InspectionTree must suppress secret keyboard_shortcut");
    let CValue::Obj(insp_val) = insp.to_cvalue() else {
        panic!("inspection cvalue must be object");
    };
    let Some(CValue::Arr(nodes_arr)) = insp_val.get("nodes") else {
        panic!("missing nodes array");
    };
    let secret_obj = nodes_arr
        .iter()
        .find_map(|n| match n {
            CValue::Obj(m) if m.get("id") == Some(&CValue::Str("viz.secret_item".to_string())) => Some(m),
            _ => None,
        })
        .unwrap();
    let Some(CValue::Obj(attrs_obj)) = secret_obj.get("attrs") else {
        panic!("missing attrs");
    };
    assert!(!attrs_obj.contains_key("keyboard_shortcut"), "inspection JSON must suppress secret keyboard_shortcut");
}
