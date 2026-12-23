//! Zero-chrome focus mode (`Tab`/`F11` with translucent HUD chips), contextual in-viewport
//! selection action strip (`1`–`5` strictly via [`ShellBus`]), and toggleable read-only visual
//! dependency-graph lens (`REQ-VIZ.SHELL.DOCK.HOST-006`, `AC-6`, `UX-INTERACTION-SPEC.md`).

use crate::bus::ShellBus;
use crate::error::ShellError;
use crate::panel::sanitize_untrusted_text;
use fid_canon::CValue;
use fid_render::scene::idtab::EntityId;
use fid_render::scene::proj::SceneGraph;
use fid_surface::{Envelope, Outcome, Projection};
use fid_types::CommandId;
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};

/// Command ID of the read-only `CORE.DEP.EDGE` query (`crates/fid-dep/src/edge/command.rs`).
pub const SHOW_DEPENDENCIES_CMD: &str = "project.show_dependencies@1";

/// One translucent floating HUD chip that remains visible in zero-chrome focus mode (`REQ-006`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HudChip {
    pub id: String,
    pub label: String,
    pub value: String,
}

impl HudChip {
    /// Constructs a sanitized [`HudChip`].
    pub fn new(id: &str, label: &str, value: &str) -> Self {
        Self {
            id: sanitize_untrusted_text(id),
            label: sanitize_untrusted_text(label),
            value: sanitize_untrusted_text(value),
        }
    }
}

/// Zero-chrome focus mode state (`REQ-VIZ.SHELL.DOCK.HOST-006`, Wave 1 `DOCK.STATBAR` AC-3 hook).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusModeState {
    active: bool,
    hud_chips: Vec<HudChip>,
    /// Pinned recording indicator slot (`VIZ.SHELL.DOCK.STATBAR` AC-3): remains visible even when
    /// docked chrome / status bar are hidden!
    recording_chip: Option<HudChip>,
}

impl FocusModeState {
    /// Creates focus mode state starting with normal chrome visible (`active == false`).
    pub fn new(hud_chips: Vec<HudChip>) -> Self {
        Self { active: false, hud_chips, recording_chip: None }
    }

    /// Whether zero-chrome focus mode is currently active.
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Whether docked shell chrome (toolbars, side panels, status bar) is currently visible.
    pub const fn chrome_visible(&self) -> bool {
        !self.active
    }

    /// Floating HUD chips remain visible in both normal and focus modes (`REQ-006`).
    pub const fn hud_chips_visible(&self) -> bool {
        true
    }

    /// Sets or clears the pinned active-recording chip (`VIZ.SHELL.DOCK.STATBAR` AC-3).
    pub fn set_recording_chip(&mut self, chip: Option<HudChip>) {
        self.recording_chip = chip;
    }

    /// Current pinned recording chip, if recording is active.
    pub fn recording_chip(&self) -> Option<&HudChip> {
        self.recording_chip.as_ref()
    }

    /// The pinned recording chip stays visible whenever present, regardless of focus mode.
    pub const fn recording_chip_visible(&self) -> bool {
        self.recording_chip.is_some()
    }

    /// Toggles focus mode and returns the new `is_active()` state.
    pub fn toggle(&mut self) -> bool {
        self.active = !self.active;
        self.active
    }

    /// Handles keyboard shortcut `"F11"` (global) or `"Tab"` (when the viewport is focused).
    /// Returns `true` when focus mode toggled.
    pub fn handle_key(&mut self, key: &str, viewport_focused: bool) -> bool {
        if key == "F11" || (key == "Tab" && viewport_focused) {
            let _ = self.toggle();
            true
        } else {
            false
        }
    }

    /// Floating HUD chips shown over the viewport.
    pub fn hud_chips(&self) -> &[HudChip] {
        &self.hud_chips
    }
}

/// One action slot (`1`..=`5`) on the contextual in-viewport selection action strip (`REQ-006`).
#[derive(Debug, Clone, PartialEq)]
pub struct ContextAction {
    /// Keyboard shortcut slot (`1..=5`).
    pub slot: u8,
    pub command_id: CommandId,
    pub label: String,
    pub default_params: CValue,
}

/// Contextual in-viewport selection action strip (`1`–`5` shortcuts bound exclusively to registry
/// commands submitted via [`ShellBus::submit`], `REQ-VIZ.SHELL.DOCK.HOST-006`, `AC-6`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContextActionStrip {
    selection_kind: Option<String>,
    actions: Vec<ContextAction>,
}

impl ContextActionStrip {
    /// Builds up to 5 GUI-exposed active actions from a verified [`fid_surface::Projection`].
    ///
    /// Commands absent from `projection`, missing `"gui"` exposure, lacking
    /// `lifecycle == Some("active")` (excluding `"deprecated"`, `"hidden"`, `"removed"`, `None`,
    /// or unknown lifecycle states), or duplicating an already-bound [`CommandId`] are excluded.
    pub fn from_projection(selection_kind: &str, projection: &Projection, preferred: &[(CommandId, CValue)]) -> Self {
        let mut actions = Vec::new();
        let mut bound = BTreeSet::new();
        for (cmd_id, params) in preferred {
            if actions.len() >= 5 {
                break;
            }
            if bound.contains(cmd_id) {
                continue;
            }
            let Some(spec) = projection.commands.iter().find(|c| &c.command_id == cmd_id) else {
                continue;
            };
            let gui_exposed = spec.exposure.iter().any(|e| e == "gui");
            let is_active = spec.lifecycle.as_deref() == Some("active");
            if !gui_exposed || !is_active {
                continue;
            }
            bound.insert(spec.command_id.clone());
            let slot = (actions.len() + 1) as u8;
            actions.push(ContextAction {
                slot,
                command_id: spec.command_id.clone(),
                label: sanitize_untrusted_text(&spec.help.title),
                default_params: params.clone(),
            });
        }
        Self { selection_kind: Some(sanitize_untrusted_text(selection_kind)), actions }
    }

    /// Selection kind label this strip was computed for.
    pub fn selection_kind(&self) -> Option<&str> {
        self.selection_kind.as_deref()
    }

    /// Bound actions ordered by shortcut slot (`1..=5`).
    pub fn actions(&self) -> &[ContextAction] {
        &self.actions
    }

    /// Invokes shortcut key `1..=5` STRICTLY through [`ShellBus::submit`] (zero side path!).
    pub fn invoke_slot(&self, slot: u8, bus: &mut ShellBus) -> Result<Envelope, ShellError> {
        if !(1..=5).contains(&slot) {
            return Err(ShellError::InvalidActionSlot(slot));
        }
        let Some(action) = self.actions.iter().find(|a| a.slot == slot) else {
            return Err(ShellError::InvalidActionSlot(slot));
        };
        Ok(bus.submit(action.command_id.clone(), action.default_params.clone()))
    }
}

/// Metrology pipeline stage shown in [`DepGraphLens`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DepStage {
    Cad,
    Scan,
    Alignment,
    Feature,
    Datum,
    Gdt,
    Report,
}

impl DepStage {
    /// Canonical lowercase wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cad => "cad",
            Self::Scan => "scan",
            Self::Alignment => "alignment",
            Self::Feature => "feature",
            Self::Datum => "datum",
            Self::Gdt => "gdt",
            Self::Report => "report",
        }
    }
}

/// One node in the read-only dependency-graph lens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepLensNode {
    pub entity_id: EntityId,
    pub label: String,
    pub stage: DepStage,
    /// Reflects `VIZ.RENDER.SCENE.STALE` (`SceneGraph::is_outdated` / `DisplayStatus::Stale`).
    pub stale: bool,
}

/// Directed edge (`from` -> `to`, meaning `to` depends on `from`) in [`DepGraphLens`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DepLensEdge {
    pub from: EntityId,
    pub to: EntityId,
}

/// Toggleable read-only visual dependency-graph lens (`REQ-VIZ.SHELL.DOCK.HOST-006`, `AC-6`).
///
/// Holds zero mutation handles and populates strictly from `R0` `project.show_dependencies@1`
/// queries over [`ShellBus::query`] combined with read-only [`SceneGraph`] staleness flags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DepGraphLens {
    visible: bool,
    nodes: BTreeMap<EntityId, DepLensNode>,
    edges: BTreeSet<DepLensEdge>,
    selected_entity: Option<EntityId>,
}

impl DepGraphLens {
    /// Toggles overlay visibility and returns the new `is_visible()` state.
    pub fn toggle(&mut self) -> bool {
        self.visible = !self.visible;
        self.visible
    }

    /// Whether the dependency-graph lens overlay is visible.
    pub const fn is_visible(&self) -> bool {
        self.visible
    }

    /// Populates nodes and direct causal edges strictly via R0 `project.show_dependencies@1`
    /// queries (`"transitive": false`) through [`ShellBus::query`] plus read-only [`SceneGraph`]
    /// stale flags.
    pub fn refresh_from_bus(
        &mut self,
        bus: &mut ShellBus,
        scene: &SceneGraph,
        entities: &[(EntityId, String, DepStage)],
    ) -> Result<(), ShellError> {
        let query_cmd = CommandId::parse(SHOW_DEPENDENCIES_CMD)
            .map_err(|e| ShellError::Data(format!("invalid command ID: {e}")))?;

        let mut next_nodes = BTreeMap::new();
        let mut next_edges = BTreeSet::new();

        for (entity_id, label, stage) in entities {
            let stale = scene.is_outdated(*entity_id);
            next_nodes.insert(
                *entity_id,
                DepLensNode { entity_id: *entity_id, label: sanitize_untrusted_text(label), stage: *stage, stale },
            );
        }

        for (entity_id, _, _) in entities {
            let mut params = BTreeMap::new();
            params.insert("element".to_string(), CValue::Str(entity_id.to_string()));
            params.insert("transitive".to_string(), CValue::Bool(false));
            let env = bus.query(query_cmd.clone(), CValue::Obj(params))?;
            if env.outcome != Outcome::Computed {
                return Err(ShellError::Data(format!(
                    "project.show_dependencies@1 for {entity_id} returned non-computed outcome {:?}",
                    env.outcome
                )));
            }
            let Some(CValue::Obj(res_obj)) = &env.result else {
                return Err(ShellError::Data(format!(
                    "project.show_dependencies@1 for {entity_id} missing object result"
                )));
            };
            let deps = parse_entity_list(res_obj.get("dependencies"), "dependencies")?;
            let dependents = parse_entity_list(res_obj.get("dependents"), "dependents")?;

            for dep in deps {
                next_edges.insert(DepLensEdge { from: dep, to: *entity_id });
            }
            for dependent in dependents {
                next_edges.insert(DepLensEdge { from: *entity_id, to: dependent });
            }
        }

        self.nodes = next_nodes;
        self.edges = next_edges;
        if let Some(sel) = self.selected_entity {
            if !self.nodes.contains_key(&sel) {
                self.selected_entity = None;
            }
        }
        Ok(())
    }

    /// Selects a node strictly for read-only inspection (emits zero bus commands).
    pub fn select_for_inspection(&mut self, entity_id: EntityId) -> Option<&DepLensNode> {
        if self.nodes.contains_key(&entity_id) {
            self.selected_entity = Some(entity_id);
            self.nodes.get(&entity_id)
        } else {
            None
        }
    }

    /// Currently inspected entity ID, if any.
    pub const fn selected_entity(&self) -> Option<EntityId> {
        self.selected_entity
    }

    /// Read-only node map ordered deterministically by [`EntityId`].
    pub fn nodes(&self) -> &BTreeMap<EntityId, DepLensNode> {
        &self.nodes
    }

    /// Read-only directed edge set ordered deterministically.
    pub fn edges(&self) -> &BTreeSet<DepLensEdge> {
        &self.edges
    }

    /// Count of nodes currently marked stale.
    pub fn stale_count(&self) -> usize {
        self.nodes.values().filter(|n| n.stale).count()
    }

    /// Deterministic RFC 8785 [`CValue`] snapshot of the lens graph.
    pub fn to_cvalue(&self) -> CValue {
        let nodes_arr: Vec<CValue> = self
            .nodes
            .values()
            .map(|n| {
                let mut m = BTreeMap::new();
                m.insert("entity_id".to_string(), CValue::Str(n.entity_id.to_string()));
                m.insert("label".to_string(), CValue::Str(n.label.clone()));
                m.insert("stage".to_string(), CValue::Str(n.stage.as_str().to_string()));
                m.insert("stale".to_string(), CValue::Bool(n.stale));
                CValue::Obj(m)
            })
            .collect();
        let edges_arr: Vec<CValue> = self
            .edges
            .iter()
            .map(|e| {
                let mut m = BTreeMap::new();
                m.insert("from".to_string(), CValue::Str(e.from.to_string()));
                m.insert("to".to_string(), CValue::Str(e.to.to_string()));
                CValue::Obj(m)
            })
            .collect();
        let mut root = BTreeMap::new();
        root.insert("edges".to_string(), CValue::Arr(edges_arr));
        root.insert("nodes".to_string(), CValue::Arr(nodes_arr));
        root.insert("stale_count".to_string(), CValue::Num(self.stale_count() as f64));
        root.insert("visible".to_string(), CValue::Bool(self.visible));
        CValue::Obj(root)
    }
}

fn parse_entity_list(val: Option<&CValue>, field: &str) -> Result<Vec<EntityId>, ShellError> {
    let Some(CValue::Arr(items)) = val else {
        return Err(ShellError::Data(format!("show_dependencies result missing array field {field:?}")));
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let CValue::Str(s) = item else {
            return Err(ShellError::Data(format!("non-string UUID in {field:?}")));
        };
        let id = Uuid::parse(s).map_err(|_| ShellError::Data(format!("invalid UUID {s:?} in {field:?}")))?;
        out.push(id);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_mode_f11_and_tab_preserve_hud_and_recording_chips() {
        let mut focus = FocusModeState::new(vec![HudChip::new("drf", "DRF", "A|B|C")]);
        focus.set_recording_chip(Some(HudChip::new("rec", "REC", "00:12")));
        assert!(focus.chrome_visible());
        assert!(focus.hud_chips_visible());
        assert!(focus.recording_chip_visible());

        // Tab does not toggle unless viewport is focused.
        assert!(!focus.handle_key("Tab", false));
        assert!(focus.chrome_visible());

        // F11 toggles chrome off while keeping HUD & recording chips visible.
        assert!(focus.handle_key("F11", false));
        assert!(!focus.chrome_visible());
        assert!(focus.hud_chips_visible());
        assert!(focus.recording_chip_visible());

        // Tab with viewport focused toggles back on.
        assert!(focus.handle_key("Tab", true));
        assert!(focus.chrome_visible());
    }

    fn test_surface_projection(
        id: &str,
        title: &str,
        exposure: &[&str],
        lifecycle: Option<&str>,
    ) -> Result<fid_surface::SurfaceProjection, ShellError> {
        let command_id = CommandId::parse(id).map_err(|e| ShellError::Data(e.to_string()))?;
        Ok(fid_surface::SurfaceProjection {
            command_id,
            major: 1,
            cli_path: vec!["probe".to_string(), "cmd".to_string()],
            mcp_name: "probe_cmd".to_string(),
            py_module: "probe".to_string(),
            py_name: "cmd".to_string(),
            mcp_projection: fid_surface::McpProjection::Exposed,
            side_effect: fid_types::SideEffect::R0,
            determinism: fid_types::Determinism::D0,
            human_only: false,
            hints: fid_surface::hints::hints(id, fid_types::SideEffect::R0, &fid_surface::hints::Declared::default()),
            params: Vec::new(),
            result: "object".to_string(),
            long_running: false,
            dry_run: false,
            help: fid_surface::DocText { title: title.to_string(), description: title.to_string() },
            effects: Vec::new(),
            exposure: exposure.iter().map(|s| (*s).to_string()).collect(),
            lifecycle: lifecycle.map(str::to_string),
            nested_path_like: false,
            command_digest: fid_types::Digest::from_bytes([0x33; 32]),
        })
    }

    #[test]
    fn context_action_strip_requires_active_lifecycle_and_deduplicates_commands() -> Result<(), ShellError> {
        let projection = Projection {
            guides: Vec::new(),
            manifest_digest: fid_types::Digest::from_bytes([0x10; 32]),
            commands: vec![
                test_surface_projection("probe.deprecated@1", "Deprecated", &["gui"], Some("deprecated"))?,
                test_surface_projection("probe.hidden@1", "Hidden", &["gui"], Some("hidden"))?,
                test_surface_projection("probe.removed@1", "Removed", &["gui"], Some("removed"))?,
                test_surface_projection("probe.none@1", "NoLifecycle", &["gui"], None)?,
                test_surface_projection("probe.unknown@1", "Unknown", &["gui"], Some("experimental"))?,
                test_surface_projection("probe.cli_only@1", "CliOnly", &["cli"], Some("active"))?,
                test_surface_projection("probe.act1@1", "Action One", &["cli", "gui"], Some("active"))?,
                test_surface_projection("probe.act2@1", "Action Two", &["gui"], Some("active"))?,
            ],
        };
        let empty = CValue::Obj(BTreeMap::new());
        let preferred = vec![
            (CommandId::parse("probe.deprecated@1").map_err(|e| ShellError::Data(e.to_string()))?, empty.clone()),
            (CommandId::parse("probe.hidden@1").map_err(|e| ShellError::Data(e.to_string()))?, empty.clone()),
            (CommandId::parse("probe.removed@1").map_err(|e| ShellError::Data(e.to_string()))?, empty.clone()),
            (CommandId::parse("probe.none@1").map_err(|e| ShellError::Data(e.to_string()))?, empty.clone()),
            (CommandId::parse("probe.unknown@1").map_err(|e| ShellError::Data(e.to_string()))?, empty.clone()),
            (CommandId::parse("probe.cli_only@1").map_err(|e| ShellError::Data(e.to_string()))?, empty.clone()),
            (CommandId::parse("probe.act1@1").map_err(|e| ShellError::Data(e.to_string()))?, empty.clone()),
            (CommandId::parse("probe.act1@1").map_err(|e| ShellError::Data(e.to_string()))?, empty.clone()),
            (CommandId::parse("probe.act2@1").map_err(|e| ShellError::Data(e.to_string()))?, empty),
        ];

        let strip = ContextActionStrip::from_projection("bore", &projection, &preferred);
        let bound: Vec<(u8, &str)> = strip.actions().iter().map(|a| (a.slot, a.command_id.as_str())).collect();
        assert_eq!(bound, vec![(1, "probe.act1@1"), (2, "probe.act2@1")]);
        Ok(())
    }

    #[test]
    fn dep_graph_lens_queries_direct_edges_only_without_transitive_shortcuts() -> Result<(), ShellError> {
        use fid_bus_api::{ApiError, ApiReply, BusCall, BusPort, ChannelInfo, PortKind, PrincipalKind};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let a = Uuid::parse("01936f00-0000-7000-8000-000000000201").map_err(|e| ShellError::Data(e.to_string()))?;
        let b = Uuid::parse("01936f00-0000-7000-8000-000000000202").map_err(|e| ShellError::Data(e.to_string()))?;
        let c = Uuid::parse("01936f00-0000-7000-8000-000000000203").map_err(|e| ShellError::Data(e.to_string()))?;

        struct ChainDepPort {
            a: Uuid,
            b: Uuid,
            c: Uuid,
            saw_transitive_true: Arc<AtomicBool>,
        }

        impl BusPort for ChainDepPort {
            fn channel(&self) -> ChannelInfo {
                ChannelInfo { kind: PortKind::Cli, identity: "user:test".to_string(), session: "test".to_string() }
            }
            fn principal_kind(&self) -> PrincipalKind {
                PrincipalKind::Human
            }
            fn confirm_human(&mut self) -> Result<(), ApiError> {
                Ok(())
            }
            fn call_cancellable(&mut self, call: &BusCall, _: std::sync::Arc<dyn fid_bus_api::CancelFlag>) -> ApiReply {
                let CValue::Obj(map) = &call.params else {
                    return ApiReply::Computed { result: None };
                };
                let transitive = matches!(map.get("transitive"), Some(CValue::Bool(true)));
                if transitive {
                    self.saw_transitive_true.store(true, Ordering::SeqCst);
                }
                let elem = match map.get("element") {
                    Some(CValue::Str(s)) => s.as_str(),
                    _ => "",
                };
                let (deps, dependents): (Vec<Uuid>, Vec<Uuid>) = if elem == self.a.to_string() {
                    (vec![], if transitive { vec![self.b, self.c] } else { vec![self.b] })
                } else if elem == self.b.to_string() {
                    (vec![self.a], vec![self.c])
                } else if elem == self.c.to_string() {
                    (if transitive { vec![self.b, self.a] } else { vec![self.b] }, vec![])
                } else {
                    (vec![], vec![])
                };
                let mut res = BTreeMap::new();
                res.insert(
                    "dependencies".to_string(),
                    CValue::Arr(deps.into_iter().map(|u| CValue::Str(u.to_string())).collect()),
                );
                res.insert(
                    "dependents".to_string(),
                    CValue::Arr(dependents.into_iter().map(|u| CValue::Str(u.to_string())).collect()),
                );
                ApiReply::Computed { result: Some(CValue::Obj(res)) }
            }
        }

        let saw_transitive_true = Arc::new(AtomicBool::new(false));
        let mut bus =
            ShellBus::new(Box::new(ChainDepPort { a, b, c, saw_transitive_true: Arc::clone(&saw_transitive_true) }));
        let scene = SceneGraph::new();
        let entities = vec![
            (a, "CAD".to_string(), DepStage::Cad),
            (b, "Scan".to_string(), DepStage::Scan),
            (c, "Feature".to_string(), DepStage::Feature),
        ];

        let mut lens = DepGraphLens::default();
        lens.refresh_from_bus(&mut bus, &scene, &entities)?;

        assert!(!saw_transitive_true.load(Ordering::SeqCst));
        let expected: BTreeSet<DepLensEdge> =
            [DepLensEdge { from: a, to: b }, DepLensEdge { from: b, to: c }].into_iter().collect();
        assert_eq!(lens.edges(), &expected);
        assert!(!lens.edges().contains(&DepLensEdge { from: a, to: c }));
        Ok(())
    }
}
