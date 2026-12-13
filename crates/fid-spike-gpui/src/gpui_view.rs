//! Real GPUI workspace view (`SpikeWorkspaceView: gpui::Render`) hosting:
//! - Toolkit-neutral [`ExternalViewportSurface`] 3D viewport panel (dirty-keyed cache, 0 readbacks)
//! - Virtualised 10,000-item element tree (`uniform_list`, `Role::Tree` -> `Role::TreeItem`)
//! - Virtualised 100,000-row × 14-column characteristic table (`uniform_list`, `Role::Table` -> `Role::Row` -> `Role::ColumnHeader`/`Role::RowHeader`/`Role::Cell`)
//! - Real GPUI keyboard dispatch (`track_focus` + `on_key_down`) driving both fixtures
//! - Genuine Taffy prepaint `Bounds<Pixels>` capture via `canvas()` observers (zero fake rects)

use crate::error::GpuiSpikeError;
use crate::panel::PanelUi;
use crate::table100k::{CharTable, CharTablePanel, Column, Status, TableAction, TableMode};
use crate::text_raster::tabular_advance_px;
use crate::theme::{Rgb8, ThemeId, ThemeTokens};
use crate::tree10k::{ElementTree, ElementTreePanel, TreeAction};
use crate::viewport::{CameraState, ExternalViewportSurface, FidRenderViewport, ViewportKey};
use gpui::accesskit;
use gpui::{
    canvas, div, fill, point, px, size, uniform_list, AnyElement, Bounds, Context, FocusHandle, InteractiveElement,
    IntoElement, KeyDownEvent, Keystroke, Modifiers, Orientation, ParentElement, Pixels, Render, Role, ScrollStrategy,
    StatefulInteractiveElement, Styled, UniformListScrollHandle, Window,
};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Columns displayed in the rendered table viewport (2 frozen `RowHeader` + 5 data `Cell`).
pub const DISPLAY_COLUMNS: [Column; 7] = [
    Column::Id,
    Column::Balloon,
    Column::Characteristic,
    Column::Nominal,
    Column::Upper,
    Column::Deviation,
    Column::Status,
];

/// Fixed visible row count in the virtualised tree `uniform_list` (exact integer multiple of row height).
pub const TREE_VISIBLE_ROWS: usize = 6;
/// Fixed visible row count in the virtualised table `uniform_list` (exact integer multiple of row height).
pub const TABLE_VISIBLE_ROWS: usize = 5;
/// Fixed character column index of the decimal point in aligned numeric cells.
const DECIMAL_DOT_CHAR_INDEX: usize = 5;

/// Active focused pane inside [`SpikeWorkspaceView`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivePane {
    Tree,
    Table,
}

/// 2D rectangle captured directly from GPUI Taffy prepaint `Bounds<Pixels>`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect2d {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect2d {
    pub fn from_gpui(bounds: Bounds<Pixels>) -> Self {
        Self {
            x: bounds.origin.x.to_f64(),
            y: bounds.origin.y.to_f64(),
            w: bounds.size.width.to_f64(),
            h: bounds.size.height.to_f64(),
        }
    }
}

/// Exportable `LayoutBox` record derived from real GPUI prepaint geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportedLayoutBox {
    pub id: String,
    pub parent_id: Option<String>,
    pub rect: Rect2d,
    pub text_bounds: Option<Rect2d>,
    pub interactive: bool,
    pub kiosk_mode: bool,
    pub decimal_column: Option<(String, f64)>,
}

/// Exportable `ProbeRegion` record derived from real GPUI prepaint geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportedProbeRegion {
    pub id: String,
    pub tag: &'static str,
    pub rect: Rect2d,
    pub min_wcag: f64,
    pub min_apca_lc: f64,
}

/// Layout and probe metadata collected during a real GPUI prepaint pass.
#[derive(Debug, Default, Clone)]
pub struct CapturedFrameLayout {
    pub boxes: BTreeMap<String, ExportedLayoutBox>,
    pub probes: BTreeMap<String, ExportedProbeRegion>,
}

impl CapturedFrameLayout {
    /// Resets collected layout boxes and probe regions before a new frame render pass.
    pub fn clear(&mut self) {
        self.boxes.clear();
        self.probes.clear();
    }

    fn record_box(&mut self, entry: ExportedLayoutBox) {
        self.boxes.insert(entry.id.clone(), entry);
    }

    fn record_probe(&mut self, entry: ExportedProbeRegion) {
        self.probes.insert(entry.id.clone(), entry);
    }
}

/// Deterministic layout metrics computed strictly from theme tokens and `scale_pct`.
#[derive(Debug, Clone, Copy)]
pub struct WorkspaceGeometry {
    pub win_w: u32,
    pub win_h: u32,
    pub font_px: f32,
    pub char_w: f32,
    pub target_min: f32,
    pub pad: f32,
    pub gap: f32,
    pub row_h: f32,
    pub toolbar_h: f32,
    pub header_h: f32,
    pub tree_pane_w: f32,
    pub table_pane_w: f32,
    pub viewport_h: f32,
    pub tree_list_h: f32,
    pub table_list_h: f32,
    pub col_widths: [f32; 7],
    pub btn_widths: [f32; 3],
    pub status_pill_w: f32,
}

/// Computes non-clipping, non-overlapping logical window and widget dimensions for `(tokens, scale_pct)`.
pub fn workspace_geometry(tokens: &ThemeTokens, scale_pct: u16) -> WorkspaceGeometry {
    let scale = f32::from(scale_pct) / 100.0;
    let base_font = if tokens.id.is_kiosk() { 15.0 } else { 14.0 };
    let font_px = (base_font * scale).round().max(10.0);
    let char_w = tabular_advance_px(font_px);
    let target_min = tokens.effective_target_min_px(scale_pct);
    let pad = (10.0 * scale).round().max(8.0);
    let gap = (8.0 * scale).round().max(6.0);
    // Reserve +2.0 px for border_1() so the inner padding box measured by Taffy strictly clears
    // target_min (>= 24 px desktop, >= 44 px floor kiosk) at every scale including 75%.
    let bordered_target_min = target_min + 2.0;
    let row_h = bordered_target_min.max((font_px + 14.0).ceil());
    let header_h = (font_px + 16.0).ceil().max(26.0);
    let toolbar_h = row_h + 18.0;

    // 7 table columns with generous padding so text never clips at any scale.
    let col_chars: [f32; 7] = [8.0, 9.0, 18.0, 12.0, 12.0, 12.0, 18.0];
    let mut col_widths = [0.0f32; 7];
    let mut table_inner_w = 0.0f32;
    for (idx, chars) in col_chars.iter().enumerate() {
        let w = (chars * char_w + 22.0).ceil().max(bordered_target_min);
        col_widths[idx] = w;
        table_inner_w += w;
    }
    let table_pane_w = table_inner_w + 18.0; // 2px border + 16px horizontal padding
    let tree_pane_w = (34.0 * char_w + 28.0).ceil().max(260.0 * scale.max(1.0));

    let btn_widths = [
        (11.0 * char_w + 24.0).ceil().max(bordered_target_min),
        (12.0 * char_w + 24.0).ceil().max(bordered_target_min),
        (10.0 * char_w + 24.0).ceil().max(bordered_target_min),
    ];
    let status_pill_w = (14.0 * char_w + 20.0).ceil();

    let tree_list_h = (TREE_VISIBLE_ROWS as f32) * row_h;
    let table_list_h = (TABLE_VISIBLE_ROWS as f32) * row_h;

    let table_pane_h = header_h + gap + table_list_h + 18.0;
    let viewport_h = (font_px * 3.0 + 120.0 * scale.max(1.0)).ceil().max(150.0);
    let right_h = viewport_h + gap + table_pane_h;
    let left_min_h = header_h + gap + tree_list_h + 18.0;
    let body_h = right_h.max(left_min_h);

    let toolbar_min_w = (24.0 * char_w + 20.0).ceil()
        + btn_widths[0]
        + btn_widths[1]
        + btn_widths[2]
        + 3.0 * status_pill_w
        + 6.0 * gap
        + 26.0;
    let body_w = tree_pane_w + gap + table_pane_w;
    let win_w = (body_w.max(toolbar_min_w) + pad * 2.0).ceil() as u32;
    let win_h = (toolbar_h + gap + body_h + pad * 2.0).ceil() as u32;

    WorkspaceGeometry {
        win_w,
        win_h,
        font_px,
        char_w,
        target_min,
        pad,
        gap,
        row_h,
        toolbar_h,
        header_h,
        tree_pane_w,
        table_pane_w,
        viewport_h,
        tree_list_h,
        table_list_h,
        col_widths,
        btn_widths,
        status_pill_w,
    }
}

/// Real GPUI root view for the M10 `VIZ.SHELL.SPKGPUI` gate spike.
pub struct SpikeWorkspaceView {
    tokens: ThemeTokens,
    scale_pct: u16,
    viewport: FidRenderViewport,
    viewport_key: ViewportKey,
    camera: CameraState,
    tree_panel: ElementTreePanel,
    table_panel: CharTablePanel,
    tree_focus: FocusHandle,
    table_focus: FocusHandle,
    tree_scroll: UniformListScrollHandle,
    table_scroll: UniformListScrollHandle,
    active_pane: ActivePane,
    tree_filter_capture: Option<String>,
    tree_rename_clear_next: bool,
    layout_sink: Rc<RefCell<CapturedFrameLayout>>,
    render_count: u64,
    last_viewport_error: Option<String>,
}

impl SpikeWorkspaceView {
    pub fn new(
        tokens: ThemeTokens,
        scale_pct: u16,
        viewport: FidRenderViewport,
        scene_digest: [u8; 32],
        tree: ElementTree,
        table: CharTable,
        cx: &mut Context<Self>,
    ) -> Self {
        let camera = CameraState::default();
        let geom = workspace_geometry(&tokens, scale_pct);
        let vp_w = (geom.table_pane_w as u32).saturating_sub(24).max(64);
        let vp_h = (geom.viewport_h as u32).saturating_sub(48).max(48);
        let viewport_key = ViewportKey { scene_digest, camera_hash: camera.hash(), physical_size: (vp_w, vp_h) };
        let tree_focus = cx.focus_handle();
        let table_focus = cx.focus_handle();

        Self {
            tokens,
            scale_pct,
            viewport,
            viewport_key,
            camera,
            tree_panel: ElementTreePanel::new(tree),
            table_panel: CharTablePanel::new(table),
            tree_focus,
            table_focus,
            tree_scroll: UniformListScrollHandle::new(),
            table_scroll: UniformListScrollHandle::new(),
            active_pane: ActivePane::Tree,
            tree_filter_capture: None,
            tree_rename_clear_next: false,
            layout_sink: Rc::new(RefCell::new(CapturedFrameLayout::default())),
            render_count: 0,
            last_viewport_error: None,
        }
    }

    pub fn set_theme_and_scale(&mut self, tokens: ThemeTokens, scale_pct: u16, cx: &mut Context<Self>) {
        let geom = workspace_geometry(&tokens, scale_pct);
        let vp_w = (geom.table_pane_w as u32).saturating_sub(24).max(64);
        let vp_h = (geom.viewport_h as u32).saturating_sub(48).max(48);
        self.tokens = tokens;
        self.scale_pct = scale_pct;
        self.viewport_key.physical_size = (vp_w, vp_h);
        cx.notify();
    }

    pub fn focus_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_pane = ActivePane::Tree;
        window.focus(&self.tree_focus, cx);
    }

    pub fn focus_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_pane = ActivePane::Table;
        window.focus(&self.table_focus, cx);
    }

    pub fn tree_panel(&self) -> &ElementTreePanel {
        &self.tree_panel
    }

    pub fn tree_panel_mut(&mut self) -> &mut ElementTreePanel {
        &mut self.tree_panel
    }

    pub fn table_panel(&self) -> &CharTablePanel {
        &self.table_panel
    }

    pub fn table_panel_mut(&mut self) -> &mut CharTablePanel {
        &mut self.table_panel
    }

    pub fn viewport(&self) -> &FidRenderViewport {
        &self.viewport
    }

    pub fn viewport_mut(&mut self) -> &mut FidRenderViewport {
        &mut self.viewport
    }

    pub fn viewport_key(&self) -> ViewportKey {
        self.viewport_key
    }

    pub fn set_camera(&mut self, camera: CameraState, cx: &mut Context<Self>) {
        self.camera = camera;
        self.viewport_key.camera_hash = camera.hash();
        cx.notify();
    }

    pub fn set_scene_digest(&mut self, scene_digest: [u8; 32], cx: &mut Context<Self>) {
        self.viewport_key.scene_digest = scene_digest;
        cx.notify();
    }

    pub fn set_viewport_size(&mut self, size: (u32, u32), cx: &mut Context<Self>) {
        self.viewport_key.physical_size = size;
        cx.notify();
    }

    pub fn scroll_table_to(&mut self, row_ix: usize, cx: &mut Context<Self>) {
        self.table_scroll.scroll_to_item(row_ix, ScrollStrategy::Top);
        cx.notify();
    }

    pub fn scroll_tree_to(&mut self, row_ix: usize, cx: &mut Context<Self>) {
        self.tree_scroll.scroll_to_item(row_ix, ScrollStrategy::Top);
        cx.notify();
    }

    pub fn render_count(&self) -> u64 {
        self.render_count
    }

    pub fn last_viewport_error(&self) -> Option<&str> {
        self.last_viewport_error.as_deref()
    }

    pub fn captured_layout(&self) -> CapturedFrameLayout {
        self.layout_sink.borrow().clone()
    }

    pub fn theme_id(&self) -> ThemeId {
        self.tokens.id
    }

    pub fn tokens(&self) -> &ThemeTokens {
        &self.tokens
    }

    pub fn scale_pct(&self) -> u16 {
        self.scale_pct
    }

    fn on_tree_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let key = ks.key.as_str();
        let mods = &ks.modifiers;

        if let Some(buf) = self.tree_filter_capture.as_mut() {
            match key {
                "enter" => {
                    let filter_text = self.tree_filter_capture.take().unwrap_or_default();
                    self.tree_panel.view.apply(&mut self.tree_panel.tree, &TreeAction::Filter(filter_text));
                    cx.notify();
                }
                "escape" => {
                    self.tree_filter_capture = None;
                    cx.notify();
                }
                "backspace" => {
                    buf.pop();
                    cx.notify();
                }
                _ => {
                    if let Some(ch) = ks.key_char.as_deref() {
                        buf.push_str(ch);
                        cx.notify();
                    }
                }
            }
            return;
        }

        if self.tree_panel.view.editing().is_some() {
            match key {
                "enter" => {
                    self.tree_rename_clear_next = false;
                    self.tree_panel.view.apply(&mut self.tree_panel.tree, &TreeAction::Enter);
                    cx.notify();
                }
                "escape" => {
                    self.tree_rename_clear_next = false;
                    self.tree_panel.view.apply(&mut self.tree_panel.tree, &TreeAction::Escape);
                    cx.notify();
                }
                "a" if mods.control => {
                    self.tree_rename_clear_next = true;
                }
                "backspace" => {
                    if self.tree_rename_clear_next {
                        self.tree_rename_clear_next = false;
                        self.tree_panel.view.apply(&mut self.tree_panel.tree, &TreeAction::Type(String::new()));
                    } else if let Some((_, cur)) = self.tree_panel.view.editing() {
                        let mut next = cur.to_string();
                        next.pop();
                        self.tree_panel.view.apply(&mut self.tree_panel.tree, &TreeAction::Type(next));
                    }
                    cx.notify();
                }
                _ => {
                    if !mods.control && !mods.alt && !mods.platform {
                        if let Some(ch) = ks.key_char.as_deref() {
                            let mut next = if self.tree_rename_clear_next {
                                self.tree_rename_clear_next = false;
                                String::new()
                            } else {
                                self.tree_panel.view.editing().map(|(_, s)| s.to_string()).unwrap_or_default()
                            };
                            next.push_str(ch);
                            self.tree_panel.view.apply(&mut self.tree_panel.tree, &TreeAction::Type(next));
                            cx.notify();
                        }
                    }
                }
            }
            return;
        }

        if mods.control && key == "f" {
            self.tree_filter_capture = Some(String::new());
            cx.notify();
            return;
        }

        let maybe_action = match (key, mods.shift, mods.control) {
            ("down", false, false) => Some(TreeAction::Down),
            ("up", false, false) => Some(TreeAction::Up),
            ("home", false, false) => Some(TreeAction::Home),
            ("end", false, false) => Some(TreeAction::End),
            ("right", false, false) => Some(TreeAction::Right),
            ("left", false, false) => Some(TreeAction::Left),
            ("down", true, false) => Some(TreeAction::ShiftDown),
            ("up", true, false) => Some(TreeAction::ShiftUp),
            ("down", false, true) => Some(TreeAction::CtrlDown),
            ("up", false, true) => Some(TreeAction::CtrlUp),
            ("space", false, false) => Some(TreeAction::Space),
            ("f2", false, false) => Some(TreeAction::F2),
            ("enter", false, false) => Some(TreeAction::Enter),
            ("escape", false, false) => Some(TreeAction::Escape),
            ("e", true, true) => Some(TreeAction::ExpandAll),
            ("c", true, true) => Some(TreeAction::CollapseAll),
            _ => None,
        };
        if let Some(action) = maybe_action {
            self.tree_panel.view.apply(&mut self.tree_panel.tree, &action);
            if let Some(focus_id) = self.tree_panel.view.focus() {
                if let Some(row_ix) = self.tree_panel.view.row_of(focus_id) {
                    self.tree_scroll.scroll_to_item(row_ix, ScrollStrategy::Nearest);
                }
            }
            cx.notify();
        }
    }

    fn on_table_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let key = ks.key.as_str();
        let mods = &ks.modifiers;

        let maybe_action = match self.table_panel.grid.mode() {
            TableMode::Filter | TableMode::Edit => match key {
                "enter" => Some(TableAction::Enter),
                "escape" => Some(TableAction::Escape),
                "backspace" => Some(TableAction::Backspace),
                _ => {
                    if !mods.control && !mods.alt && !mods.platform {
                        ks.key_char.as_deref().filter(|s| !s.is_empty()).map(|s| TableAction::Type(s.to_string()))
                    } else {
                        None
                    }
                }
            },
            TableMode::Grid => match (key, mods.shift, mods.control, mods.alt) {
                ("up", false, false, false) => Some(TableAction::Up),
                ("down", false, false, false) => Some(TableAction::Down),
                ("left", false, false, false) => Some(TableAction::Left),
                ("right", false, false, false) => Some(TableAction::Right),
                ("pageup", false, false, false) => Some(TableAction::PageUp),
                ("pagedown", false, false, false) => Some(TableAction::PageDown),
                ("home", false, false, false) => Some(TableAction::Home),
                ("end", false, false, false) => Some(TableAction::End),
                ("home", false, true, false) => Some(TableAction::CtrlHome),
                ("end", false, true, false) => Some(TableAction::CtrlEnd),
                ("up", true, false, false) => Some(TableAction::ShiftUp),
                ("down", true, false, false) => Some(TableAction::ShiftDown),
                ("left", true, false, false) => Some(TableAction::ShiftLeft),
                ("right", true, false, false) => Some(TableAction::ShiftRight),
                ("a", false, false, true) => Some(TableAction::SortAsc),
                ("d", false, false, true) => Some(TableAction::SortDesc),
                ("x", false, false, true) => Some(TableAction::SortClear),
                ("f", false, true, false) => Some(TableAction::FocusFilter),
                ("backspace", false, false, false) => Some(TableAction::Backspace),
                ("enter", false, false, false) => Some(TableAction::Enter),
                ("f2", false, false, false) => Some(TableAction::F2),
                ("escape", false, false, false) => Some(TableAction::Escape),
                ("c", false, true, false) => Some(TableAction::Copy),
                ("left", false, false, true) => Some(TableAction::MoveLeft),
                ("right", false, false, true) => Some(TableAction::MoveRight),
                ("-", false, false, true) => Some(TableAction::Narrow),
                ("=", false, false, true) => Some(TableAction::Widen),
                ("g", false, true, false) => Some(TableAction::FlyTo),
                _ => {
                    if !mods.control && !mods.alt && !mods.platform {
                        ks.key_char.as_deref().filter(|s| !s.is_empty()).map(|s| TableAction::Type(s.to_string()))
                    } else {
                        None
                    }
                }
            },
        };

        if let Some(action) = maybe_action {
            if self.table_panel.grid.apply_mut(&mut self.table_panel.table, &action) {
                self.table_panel.grid.refresh(&self.table_panel.table);
            }
            if let Some(pos) = self.table_panel.grid.focus_pos() {
                self.table_scroll.scroll_to_item(pos, ScrollStrategy::Nearest);
            }
            cx.notify();
        }
    }
}

/// Converts a [`TreeAction`] into the exact sequence of real GPUI [`Keystroke`]s dispatched to
/// [`SpikeWorkspaceView`].
pub fn tree_action_to_keystrokes(action: &TreeAction) -> Vec<Keystroke> {
    match action {
        TreeAction::Down => vec![plain_key("down")],
        TreeAction::Up => vec![plain_key("up")],
        TreeAction::Home => vec![plain_key("home")],
        TreeAction::End => vec![plain_key("end")],
        TreeAction::Right => vec![plain_key("right")],
        TreeAction::Left => vec![plain_key("left")],
        TreeAction::ShiftDown => vec![mod_key("down", true, false, false)],
        TreeAction::ShiftUp => vec![mod_key("up", true, false, false)],
        TreeAction::CtrlDown => vec![mod_key("down", false, true, false)],
        TreeAction::CtrlUp => vec![mod_key("up", false, true, false)],
        TreeAction::Space => vec![plain_key("space")],
        TreeAction::F2 => vec![plain_key("f2")],
        TreeAction::Enter => vec![plain_key("enter")],
        TreeAction::Escape => vec![plain_key("escape")],
        TreeAction::ExpandAll => vec![mod_key("e", true, true, false)],
        TreeAction::CollapseAll => vec![mod_key("c", true, true, false)],
        TreeAction::Type(text) => {
            let mut out = vec![mod_key("a", false, true, false), plain_key("backspace")];
            for ch in text.chars() {
                out.push(char_key(ch));
            }
            out
        }
        TreeAction::Filter(text) => {
            let mut out = vec![mod_key("f", false, true, false)];
            for ch in text.chars() {
                out.push(char_key(ch));
            }
            out.push(plain_key("enter"));
            out
        }
    }
}

/// Converts a [`TableAction`] into the exact sequence of real GPUI [`Keystroke`]s dispatched to
/// [`SpikeWorkspaceView`].
pub fn table_action_to_keystrokes(action: &TableAction) -> Vec<Keystroke> {
    match action {
        TableAction::Up => vec![plain_key("up")],
        TableAction::Down => vec![plain_key("down")],
        TableAction::Left => vec![plain_key("left")],
        TableAction::Right => vec![plain_key("right")],
        TableAction::PageUp => vec![plain_key("pageup")],
        TableAction::PageDown => vec![plain_key("pagedown")],
        TableAction::Home => vec![plain_key("home")],
        TableAction::End => vec![plain_key("end")],
        TableAction::CtrlHome => vec![mod_key("home", false, true, false)],
        TableAction::CtrlEnd => vec![mod_key("end", false, true, false)],
        TableAction::ShiftUp => vec![mod_key("up", true, false, false)],
        TableAction::ShiftDown => vec![mod_key("down", true, false, false)],
        TableAction::ShiftLeft => vec![mod_key("left", true, false, false)],
        TableAction::ShiftRight => vec![mod_key("right", true, false, false)],
        TableAction::SortAsc => vec![mod_key("a", false, false, true)],
        TableAction::SortDesc => vec![mod_key("d", false, false, true)],
        TableAction::SortClear => vec![mod_key("x", false, false, true)],
        TableAction::FocusFilter => vec![mod_key("f", false, true, false)],
        TableAction::Backspace => vec![plain_key("backspace")],
        TableAction::Enter => vec![plain_key("enter")],
        TableAction::F2 => vec![plain_key("f2")],
        TableAction::Escape => vec![plain_key("escape")],
        TableAction::Copy => vec![mod_key("c", false, true, false)],
        TableAction::MoveLeft => vec![mod_key("left", false, false, true)],
        TableAction::MoveRight => vec![mod_key("right", false, false, true)],
        TableAction::Narrow => vec![mod_key("-", false, false, true)],
        TableAction::Widen => vec![mod_key("=", false, false, true)],
        TableAction::FlyTo => vec![mod_key("g", false, true, false)],
        TableAction::Type(text) => text.chars().map(char_key).collect(),
    }
}

fn plain_key(key: &str) -> Keystroke {
    Keystroke { modifiers: Modifiers::default(), key: key.to_string(), key_char: None }
}

fn mod_key(key: &str, shift: bool, control: bool, alt: bool) -> Keystroke {
    Keystroke {
        modifiers: Modifiers { control, alt, shift, platform: false, function: false },
        key: key.to_string(),
        key_char: None,
    }
}

fn char_key(ch: char) -> Keystroke {
    let s = ch.to_string();
    Keystroke { modifiers: Modifiers::default(), key: s.clone(), key_char: Some(s) }
}

/// Layout and contrast-probe specification attached to a GPUI element via [`layout_observer`].
pub struct BoxRecordSpec {
    pub id: String,
    pub parent_id: Option<String>,
    pub interactive: bool,
    pub kiosk_mode: bool,
    pub text_left_offset: Option<f64>,
    pub text_len_chars: usize,
    pub font_px: f64,
    pub char_w: f64,
    pub decimal_col: Option<(String, f64)>,
    pub probe_tag: Option<&'static str>,
    pub min_wcag: f64,
    pub min_apca_lc: f64,
}

fn compute_text_bounds(rect: Rect2d, left_off: f64, text_len_chars: usize, font_px: f64, char_w: f64) -> Rect2d {
    let tw = text_len_chars as f64 * char_w;
    let th = font_px;
    let ty = rect.y + (rect.h - th) * 0.5;
    Rect2d { x: rect.x + left_off, y: ty, w: tw, h: th }
}

fn build_layout_box(rect: Rect2d, spec: &BoxRecordSpec) -> ExportedLayoutBox {
    let text_bounds = spec
        .text_left_offset
        .map(|left_off| compute_text_bounds(rect, left_off, spec.text_len_chars, spec.font_px, spec.char_w));
    let decimal_column = spec.decimal_col.as_ref().map(|(col, x_off)| (col.clone(), rect.x + *x_off));
    ExportedLayoutBox {
        id: spec.id.clone(),
        parent_id: spec.parent_id.clone(),
        rect,
        text_bounds,
        interactive: spec.interactive,
        kiosk_mode: spec.kiosk_mode,
        decimal_column,
    }
}

fn build_probe_region(rect: Rect2d, spec: &BoxRecordSpec) -> Option<ExportedProbeRegion> {
    let tag = spec.probe_tag?;
    // Inset by 3 px inside the padding box so top-left (x0, y0) lands on pure local background
    // fill while enclosing rendered glyphs. Never drop probes on collapsed boxes so `audit-ui`
    // emits `NS-VIS-EMPTY-REGION` / `NS-VIS-NO-GLYPHS` instead of silently skipping them.
    let inset = 3.0;
    let w = (rect.w - inset * 2.0).floor().max(0.0);
    let h = (rect.h - inset * 2.0).floor().max(0.0);
    Some(ExportedProbeRegion {
        id: format!("probe-{}", spec.id),
        tag,
        rect: Rect2d { x: (rect.x + inset).floor(), y: (rect.y + inset).floor(), w, h },
        min_wcag: spec.min_wcag,
        min_apca_lc: spec.min_apca_lc,
    })
}

/// Attaches a zero-paint GPUI `canvas` observer that records real Taffy prepaint bounds,
/// unclamped shaped text extents, decimal-point column anchors, and contrast probe regions.
pub fn layout_observer(sink: Rc<RefCell<CapturedFrameLayout>>, spec: BoxRecordSpec) -> AnyElement {
    canvas(
        move |bounds, _window, _cx| {
            let rect = Rect2d::from_gpui(bounds);
            let layout_box = build_layout_box(rect, &spec);
            let probe = build_probe_region(rect, &spec);

            let mut guard = sink.borrow_mut();
            guard.record_box(layout_box);
            if let Some(region) = probe {
                guard.record_probe(region);
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

/// Computes left padding to align decimal points up to [`DECIMAL_DOT_CHAR_INDEX`] and returns
/// the true rendered decimal-point x-offset (`left_pad + dot_idx * char_w`) relative to the box.
pub fn decimal_alignment_offset(value: &str, pad_left: f32, char_w: f32) -> (f32, Option<f64>) {
    if let Some(dot_idx) = value.chars().position(|c| c == '.') {
        let shift_chars = DECIMAL_DOT_CHAR_INDEX.saturating_sub(dot_idx);
        let left_pad = pad_left + (shift_chars as f32) * char_w;
        let dot_x_off = f64::from(left_pad) + (dot_idx as f64) * f64::from(char_w);
        (left_pad, Some(dot_x_off))
    } else {
        (pad_left, None)
    }
}

fn truncate_display(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for ch in text.chars().take(max_chars) {
        out.push(ch);
    }
    out
}

fn status_color(tokens: &ThemeTokens, status: Status) -> Rgb8 {
    match status {
        Status::Pass => tokens.status_conforms,
        Status::Warn => tokens.status_stale,
        Status::Fail => tokens.status_nonconforms,
        Status::NotMeasured => tokens.status_not_evaluated,
    }
}

impl Render for SpikeWorkspaceView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_count = self.render_count.saturating_add(1);
        self.layout_sink.borrow_mut().clear();

        // Present the 3D viewport through the dirty-keyed ExternalViewportSurface contract.
        // On UI-only scroll/filter frames with unchanged ViewportKey, delta render_3d_passes == 0.
        match self.viewport.present(self.viewport_key, self.tokens.surface_inverse.to_array()) {
            Ok(_) => self.last_viewport_error = None,
            Err(err) => self.last_viewport_error = Some(err.to_string()),
        }

        let geom = workspace_geometry(&self.tokens, self.scale_pct);
        let kiosk = self.tokens.id.is_kiosk();
        let min_wcag = self.tokens.text_min_wcag();
        let min_apca = self.tokens.text_min_apca_lc();
        // Status labels have their own floor (D-061), as in `fid-shell`'s export probes.
        let min_apca_status = self.tokens.status_min_apca_lc();
        let sink = self.layout_sink.clone();

        let vp_metrics = self.viewport.metrics();
        let vp_seed = self.viewport.preview_digest_seed();
        let vp_caption = format!(
            "3D Viewport passes:{} hits:{} rd:{}",
            vp_metrics.render_3d_passes, vp_metrics.ui_only_cache_hits, vp_metrics.interactive_readbacks
        );

        let title_text = format!("MM GPUI {} {}%", self.tokens.id.as_str(), self.scale_pct);
        let title_w = (20.0 * geom.char_w + 18.0).ceil();

        let toolbar_title = div()
            .relative()
            .flex()
            .items_center()
            .w(px(title_w))
            .h(px(geom.row_h))
            .px(px(8.0))
            .bg(self.tokens.surface_sunken.to_gpui_rgba())
            .text_color(self.tokens.text_primary.to_gpui_hsla())
            .text_size(px(geom.font_px))
            .line_height(px(geom.font_px))
            .child(title_text.clone())
            .child(layout_observer(
                sink.clone(),
                BoxRecordSpec {
                    id: "toolbar-title".to_string(),
                    parent_id: Some("toolbar".to_string()),
                    interactive: false,
                    kiosk_mode: kiosk,
                    text_left_offset: Some(8.0),
                    text_len_chars: title_text.chars().count(),
                    font_px: f64::from(geom.font_px),
                    char_w: f64::from(geom.char_w),
                    decimal_col: None,
                    probe_tag: Some("text"),
                    min_wcag,
                    min_apca_lc: min_apca,
                },
            ));

        let mk_btn = |id: &'static str, label: &'static str, width: f32, active: bool| {
            let bg = if active { self.tokens.brand_accent } else { self.tokens.surface_raised };
            let fg = if active { self.tokens.brand_on_accent } else { self.tokens.text_primary };
            div()
                .relative()
                .flex()
                .items_center()
                .w(px(width))
                .min_w(px(geom.target_min))
                .h(px(geom.row_h))
                .min_h(px(geom.target_min))
                .px(px(10.0))
                .bg(bg.to_gpui_rgba())
                .border_1()
                .border_color(self.tokens.border_strong.to_gpui_hsla())
                .text_color(fg.to_gpui_hsla())
                .text_size(px(geom.font_px))
                .line_height(px(geom.font_px))
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                .focusable()
                .child(label)
                .child(layout_observer(
                    sink.clone(),
                    BoxRecordSpec {
                        id: id.to_string(),
                        parent_id: Some("toolbar".to_string()),
                        interactive: true,
                        kiosk_mode: kiosk,
                        text_left_offset: Some(10.0),
                        text_len_chars: label.chars().count(),
                        font_px: f64::from(geom.font_px),
                        char_w: f64::from(geom.char_w),
                        decimal_col: None,
                        probe_tag: Some("text"),
                        min_wcag,
                        min_apca_lc: min_apca,
                    },
                ))
        };

        let mk_status_pill = |id: &'static str, text: &'static str, fg: Rgb8| {
            div()
                .relative()
                .flex()
                .items_center()
                .w(px(geom.status_pill_w))
                .h(px(geom.row_h))
                .px(px(8.0))
                .bg(self.tokens.surface_raised.to_gpui_rgba())
                .border_1()
                .border_color(self.tokens.border_strong.to_gpui_hsla())
                .text_color(fg.to_gpui_hsla())
                .text_size(px(geom.font_px))
                .line_height(px(geom.font_px))
                .child(text)
                .child(layout_observer(
                    sink.clone(),
                    BoxRecordSpec {
                        id: id.to_string(),
                        parent_id: Some("toolbar".to_string()),
                        interactive: false,
                        kiosk_mode: kiosk,
                        text_left_offset: Some(8.0),
                        text_len_chars: text.chars().count(),
                        font_px: f64::from(geom.font_px),
                        char_w: f64::from(geom.char_w),
                        decimal_col: None,
                        probe_tag: Some("text"),
                        min_wcag,
                        min_apca_lc: min_apca_status,
                    },
                ))
        };

        let toolbar = div()
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .w_full()
            .h(px(geom.toolbar_h))
            .px(px(10.0))
            .gap(px(geom.gap))
            .bg(self.tokens.surface_sunken.to_gpui_rgba())
            .border_1()
            .border_color(self.tokens.border_strong.to_gpui_hsla())
            .child(toolbar_title)
            .child(mk_btn("btn-tree-focus", "Tree 10k", geom.btn_widths[0], self.active_pane == ActivePane::Tree))
            .child(mk_btn("btn-table-focus", "Table 100k", geom.btn_widths[1], self.active_pane == ActivePane::Table))
            .child(mk_btn("btn-fly-to", "Fly To", geom.btn_widths[2], false))
            .child(mk_status_pill("status-conforms", "[OK] Pass", self.tokens.status_conforms))
            .child(mk_status_pill("status-nonconforms", "[X] Fail", self.tokens.status_nonconforms))
            .child(mk_status_pill("status-stale", "[!] Stale", self.tokens.status_stale))
            .child(layout_observer(
                sink.clone(),
                BoxRecordSpec {
                    id: "toolbar".to_string(),
                    parent_id: Some("root-workspace".to_string()),
                    interactive: false,
                    kiosk_mode: kiosk,
                    text_left_offset: None,
                    text_len_chars: 0,
                    font_px: f64::from(geom.font_px),
                    char_w: f64::from(geom.char_w),
                    decimal_col: None,
                    probe_tag: None,
                    min_wcag,
                    min_apca_lc: min_apca,
                },
            ));

        // Left pane: virtualised 10k Element Tree inside Role::Tree
        let tree_header_text = format!(
            "{} ({}/{})",
            self.tree_panel.title(),
            self.tree_panel.visible_count(),
            self.tree_panel.total_count()
        );
        let tree_header = div()
            .relative()
            .flex()
            .items_center()
            .w_full()
            .h(px(geom.header_h))
            .px(px(8.0))
            .bg(self.tokens.surface_sunken.to_gpui_rgba())
            .border_1()
            .border_color(self.tokens.border_subtle.to_gpui_hsla())
            .text_color(self.tokens.text_secondary.to_gpui_hsla())
            .text_size(px(geom.font_px))
            .line_height(px(geom.font_px))
            .child(tree_header_text.clone())
            .child(layout_observer(
                sink.clone(),
                BoxRecordSpec {
                    id: "tree-header".to_string(),
                    parent_id: Some("element-tree-pane".to_string()),
                    interactive: false,
                    kiosk_mode: kiosk,
                    text_left_offset: Some(8.0),
                    text_len_chars: tree_header_text.chars().count(),
                    font_px: f64::from(geom.font_px),
                    char_w: f64::from(geom.char_w),
                    decimal_col: None,
                    probe_tag: Some("text"),
                    min_wcag,
                    min_apca_lc: min_apca,
                },
            ));

        let tree_row_count = self.tree_panel.view.rows().len();
        let tree_list = uniform_list(
            "tree-uniform-list",
            tree_row_count,
            cx.processor(move |view, range: std::ops::Range<usize>, _window, _cx| {
                let mut items = Vec::with_capacity(range.len());
                let max_chars = 24usize;
                for row_ix in range {
                    let Some(row) = view.tree_panel.view.rows().get(row_ix).copied() else {
                        continue;
                    };
                    let Some(info) = view.tree_panel.view.a11y(&view.tree_panel.tree, row_ix) else {
                        continue;
                    };
                    let focused = view.tree_panel.view.focus() == Some(row.id);
                    let bg = if info.selected || focused { view.tokens.brand_subtle } else { view.tokens.surface_base };
                    let marker = match info.expanded {
                        Some(true) => "v ",
                        Some(false) => "> ",
                        None => "- ",
                    };
                    let indent = (row.level.saturating_sub(1).min(4) as f32) * 8.0;
                    let pad_left = 8.0 + indent;
                    let text_shown = truncate_display(&format!("{marker}{}", info.name), max_chars);
                    let box_id = format!("tree-row-{row_ix}");
                    let mut el = div()
                        .relative()
                        .flex()
                        .items_center()
                        .w_full()
                        .h(px(geom.row_h))
                        .min_h(px(geom.target_min))
                        .pl(px(pad_left))
                        .pr(px(8.0))
                        .bg(bg.to_gpui_rgba())
                        .border_1()
                        .border_color(view.tokens.border_subtle.to_gpui_hsla())
                        .text_color(view.tokens.text_primary.to_gpui_hsla())
                        .text_size(px(geom.font_px))
                        .line_height(px(geom.font_px))
                        .id(("tree-item", row.id))
                        .role(Role::TreeItem)
                        .aria_label(info.name.clone())
                        .aria_selected(info.selected)
                        .aria_level(info.level)
                        .aria_position_in_set(info.position_in_set)
                        .aria_size_of_set(info.size_of_set)
                        .focusable();
                    if let Some(exp) = info.expanded {
                        el = el.aria_expanded(exp);
                    }
                    let probe = if row_ix < 2 { Some("text") } else { None };
                    items.push(el.child(text_shown.clone()).child(layout_observer(
                        view.layout_sink.clone(),
                        BoxRecordSpec {
                            id: box_id,
                            parent_id: Some("tree-list".to_string()),
                            interactive: true,
                            kiosk_mode: kiosk,
                            text_left_offset: Some(f64::from(pad_left)),
                            text_len_chars: text_shown.chars().count(),
                            font_px: f64::from(geom.font_px),
                            char_w: f64::from(geom.char_w),
                            decimal_col: None,
                            probe_tag: probe,
                            min_wcag,
                            min_apca_lc: min_apca,
                        },
                    )));
                }
                items
            }),
        )
        .track_scroll(&self.tree_scroll)
        .w_full()
        .h(px(geom.tree_list_h));

        let tree_container = div()
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .h(px(geom.tree_list_h))
            .id("element-tree")
            .role(Role::Tree)
            .aria_label(self.tree_panel.title())
            .aria_orientation(Orientation::Vertical)
            .aria_size_of_set(tree_row_count.max(1))
            .track_focus(&self.tree_focus)
            .on_key_down(cx.listener(Self::on_tree_key_down))
            .child(tree_list)
            .child(layout_observer(
                sink.clone(),
                BoxRecordSpec {
                    id: "tree-list".to_string(),
                    parent_id: Some("element-tree-pane".to_string()),
                    interactive: false,
                    kiosk_mode: kiosk,
                    text_left_offset: None,
                    text_len_chars: 0,
                    font_px: f64::from(geom.font_px),
                    char_w: f64::from(geom.char_w),
                    decimal_col: None,
                    probe_tag: None,
                    min_wcag,
                    min_apca_lc: min_apca,
                },
            ));

        let tree_pane = div()
            .relative()
            .flex()
            .flex_col()
            .w(px(geom.tree_pane_w))
            .h_full()
            .p(px(8.0))
            .gap(px(geom.gap))
            .bg(self.tokens.surface_raised.to_gpui_rgba())
            .border_1()
            .border_color(self.tokens.border_strong.to_gpui_hsla())
            .child(tree_header)
            .child(tree_container)
            .child(layout_observer(
                sink.clone(),
                BoxRecordSpec {
                    id: "element-tree-pane".to_string(),
                    parent_id: Some("workspace-body".to_string()),
                    interactive: false,
                    kiosk_mode: kiosk,
                    text_left_offset: None,
                    text_len_chars: 0,
                    font_px: f64::from(geom.font_px),
                    char_w: f64::from(geom.char_w),
                    decimal_col: None,
                    probe_tag: None,
                    min_wcag,
                    min_apca_lc: min_apca,
                },
            ));

        // Right top: 3D ExternalViewportSurface canvas panel
        let accent_hsla = self.tokens.brand_accent.to_gpui_hsla();
        let grid_hsla = self.tokens.border_strong.to_gpui_hsla();
        let viewport_canvas = canvas(
            |_bounds, _window, _cx| {},
            move |bounds, (), window, _cx| {
                // Paint deterministic metrology datum axes & bore frame driven by the cached
                // ExternalViewportSurface key (zero GPU->CPU readback).
                let bx = bounds.origin.x.as_f32();
                let by = bounds.origin.y.as_f32();
                let bw = bounds.size.width.as_f32().max(1.0);
                let bh = bounds.size.height.as_f32().max(1.0);
                let shift = ((vp_seed & 0xF) as f32) - 8.0;
                let frame_w = (bw * 0.45).max(20.0);
                let frame_h = (bh * 0.55).max(16.0);
                let fx = bx + (bw - frame_w) * 0.5 + shift;
                let fy = by + (bh - frame_h) * 0.5;
                window.paint_quad(fill(Bounds::new(point(px(fx), px(fy)), size(px(frame_w), px(3.0))), accent_hsla));
                window.paint_quad(fill(
                    Bounds::new(point(px(fx), px(fy + frame_h - 3.0)), size(px(frame_w), px(3.0))),
                    accent_hsla,
                ));
                window.paint_quad(fill(
                    Bounds::new(point(px(bx + bw * 0.5), px(by + 4.0)), size(px(2.0), px(bh - 8.0))),
                    grid_hsla,
                ));
                window.paint_quad(fill(
                    Bounds::new(point(px(bx + 8.0), px(by + bh * 0.5)), size(px(bw - 16.0), px(2.0))),
                    grid_hsla,
                ));
            },
        )
        .w_full()
        .flex_1();

        let viewport_header = div()
            .relative()
            .flex()
            .items_center()
            .w_full()
            .h(px(geom.header_h))
            .px(px(8.0))
            .bg(self.tokens.surface_inverse.to_gpui_rgba())
            .text_color(self.tokens.text_inverse.to_gpui_hsla())
            .text_size(px(geom.font_px))
            .line_height(px(geom.font_px))
            .child(vp_caption.clone())
            .child(layout_observer(
                sink.clone(),
                BoxRecordSpec {
                    id: "viewport-caption".to_string(),
                    parent_id: Some("viewport-pane".to_string()),
                    interactive: false,
                    kiosk_mode: kiosk,
                    text_left_offset: Some(8.0),
                    text_len_chars: vp_caption.chars().count(),
                    font_px: f64::from(geom.font_px),
                    char_w: f64::from(geom.char_w),
                    decimal_col: None,
                    probe_tag: Some("text"),
                    min_wcag,
                    min_apca_lc: min_apca,
                },
            ));

        let viewport_pane = div()
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .h(px(geom.viewport_h))
            .p(px(8.0))
            .gap(px(4.0))
            .bg(self.tokens.surface_inverse.to_gpui_rgba())
            .border_1()
            .border_color(self.tokens.border_strong.to_gpui_hsla())
            .child(viewport_header)
            .child(viewport_canvas)
            .child(layout_observer(
                sink.clone(),
                BoxRecordSpec {
                    id: "viewport-pane".to_string(),
                    parent_id: Some("right-column".to_string()),
                    interactive: false,
                    kiosk_mode: kiosk,
                    text_left_offset: None,
                    text_len_chars: 0,
                    font_px: f64::from(geom.font_px),
                    char_w: f64::from(geom.char_w),
                    decimal_col: None,
                    probe_tag: None,
                    min_wcag,
                    min_apca_lc: min_apca,
                },
            ));

        // Right bottom: virtualised 100k Characteristic Table inside Role::Table
        let mut header_row = div()
            .relative()
            .flex()
            .flex_row()
            .w_full()
            .h(px(geom.header_h))
            .bg(self.tokens.surface_sunken.to_gpui_rgba())
            .id("table-header-row")
            .role(Role::Row)
            .aria_row_index(0);

        for (col_ix, col) in DISPLAY_COLUMNS.iter().copied().enumerate() {
            let hdr_label = self.table_panel.grid.header_label(col);
            let title = col.title();
            let col_w = geom.col_widths[col_ix];
            let hdr_id = format!("col-hdr-{}", col.key());
            let probe = if col_ix == 0 || col_ix == 3 { Some("text") } else { None };
            header_row = header_row.child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .w(px(col_w))
                    .h_full()
                    .px(px(8.0))
                    .bg(self.tokens.surface_sunken.to_gpui_rgba())
                    .border_1()
                    .border_color(self.tokens.border_subtle.to_gpui_hsla())
                    .text_color(self.tokens.text_secondary.to_gpui_hsla())
                    .text_size(px(geom.font_px))
                    .line_height(px(geom.font_px))
                    .id(("col-hdr", col_ix))
                    .role(Role::ColumnHeader)
                    .aria_label(hdr_label)
                    .aria_column_index(col_ix)
                    .child(title)
                    .child(layout_observer(
                        sink.clone(),
                        BoxRecordSpec {
                            id: hdr_id,
                            parent_id: Some("table-header-row".to_string()),
                            interactive: false,
                            kiosk_mode: kiosk,
                            text_left_offset: Some(8.0),
                            text_len_chars: title.chars().count(),
                            font_px: f64::from(geom.font_px),
                            char_w: f64::from(geom.char_w),
                            decimal_col: None,
                            probe_tag: probe,
                            min_wcag,
                            min_apca_lc: min_apca,
                        },
                    )),
            );
        }
        header_row = header_row.child(layout_observer(
            sink.clone(),
            BoxRecordSpec {
                id: "table-header-row".to_string(),
                parent_id: Some("table-pane".to_string()),
                interactive: false,
                kiosk_mode: kiosk,
                text_left_offset: None,
                text_len_chars: 0,
                font_px: f64::from(geom.font_px),
                char_w: f64::from(geom.char_w),
                decimal_col: None,
                probe_tag: None,
                min_wcag,
                min_apca_lc: min_apca,
            },
        ));

        let table_row_count = self.table_panel.grid.view().len();
        let table_list = uniform_list(
            "table-uniform-list",
            table_row_count,
            cx.processor(move |view, range: std::ops::Range<usize>, _window, _cx| {
                let mut rows_out = Vec::with_capacity(range.len());
                for pos in range {
                    let Some(&row_id) = view.table_panel.grid.view().get(pos) else {
                        continue;
                    };
                    let Some(row_data) = view.table_panel.table.get(row_id) else {
                        continue;
                    };
                    let is_focused_row = view.table_panel.grid.focus_row() == Some(row_id);
                    let row_bg = if is_focused_row { view.tokens.brand_subtle } else { view.tokens.surface_raised };
                    let row_box_id = format!("table-row-{pos}");
                    let mut row_div = div()
                        .relative()
                        .flex()
                        .flex_row()
                        .w_full()
                        .h(px(geom.row_h))
                        .min_h(px(geom.target_min))
                        .id(("table-row", pos))
                        .role(Role::Row)
                        .aria_row_index(pos + 1);

                    for (col_ix, col) in DISPLAY_COLUMNS.iter().copied().enumerate() {
                        let col_w = geom.col_widths[col_ix];
                        let safe_val = row_data.display_text(col);
                        let display_val = if col == Column::Status {
                            format!("{} {}", row_data.status.cue_prefix(), row_data.status.word())
                        } else {
                            safe_val.clone()
                        };
                        let fg = if col == Column::Status {
                            status_color(&view.tokens, row_data.status)
                        } else if col.numeric() {
                            view.tokens.text_value_measured
                        } else {
                            view.tokens.text_primary
                        };
                        let cell_bg = if col == Column::Status { view.tokens.surface_raised } else { row_bg };

                        let (pad_left, dot_x_off) = if col.numeric() {
                            decimal_alignment_offset(&display_val, 8.0, geom.char_w)
                        } else {
                            (8.0, None)
                        };

                        let a11y = view.table_panel.grid.a11y(&view.table_panel.table, pos, col);
                        let aria_label = a11y.as_ref().map_or_else(|| display_val.clone(), |a| a.label());
                        let aria_val = if safe_val.is_empty() { "-".to_string() } else { safe_val };
                        let role = if col_ix < 2 { Role::RowHeader } else { Role::Cell };
                        let cell_box_id = format!("cell-r{pos}-c{col_ix}");
                        let probe =
                            if pos == 0 && (col_ix == 2 || col_ix == 3 || col_ix == 6) { Some("text") } else { None };
                        let decimal_col = dot_x_off.map(|x_off| (col.key().to_string(), x_off));

                        row_div = row_div.child(
                            div()
                                .relative()
                                .flex()
                                .items_center()
                                .w(px(col_w))
                                .h_full()
                                .pl(px(pad_left))
                                .pr(px(6.0))
                                .bg(cell_bg.to_gpui_rgba())
                                .border_1()
                                .border_color(view.tokens.border_subtle.to_gpui_hsla())
                                .text_color(fg.to_gpui_hsla())
                                .text_size(px(geom.font_px))
                                .line_height(px(geom.font_px))
                                .id(("tbl-cell", pos * 16 + col_ix))
                                .role(role)
                                .aria_label(aria_label)
                                .aria_value(aria_val)
                                .aria_row_index(pos + 1)
                                .aria_column_index(col_ix)
                                .child(display_val.clone())
                                .child(layout_observer(
                                    view.layout_sink.clone(),
                                    BoxRecordSpec {
                                        id: cell_box_id,
                                        parent_id: Some(row_box_id.clone()),
                                        interactive: false,
                                        kiosk_mode: kiosk,
                                        text_left_offset: Some(f64::from(pad_left)),
                                        text_len_chars: display_val.chars().count(),
                                        font_px: f64::from(geom.font_px),
                                        char_w: f64::from(geom.char_w),
                                        decimal_col,
                                        probe_tag: probe,
                                        min_wcag,
                                        min_apca_lc: if col == Column::Status { min_apca_status } else { min_apca },
                                    },
                                )),
                        );
                    }

                    row_div = row_div.child(layout_observer(
                        view.layout_sink.clone(),
                        BoxRecordSpec {
                            id: row_box_id,
                            parent_id: Some("table-list".to_string()),
                            interactive: false,
                            kiosk_mode: kiosk,
                            text_left_offset: None,
                            text_len_chars: 0,
                            font_px: f64::from(geom.font_px),
                            char_w: f64::from(geom.char_w),
                            decimal_col: None,
                            probe_tag: None,
                            min_wcag,
                            min_apca_lc: min_apca,
                        },
                    ));
                    rows_out.push(row_div);
                }
                rows_out
            }),
        )
        .track_scroll(&self.table_scroll)
        .w_full()
        .h(px(geom.table_list_h));

        let table_list_wrap =
            div().relative().flex().flex_col().w_full().h(px(geom.table_list_h)).child(table_list).child(
                layout_observer(
                    sink.clone(),
                    BoxRecordSpec {
                        id: "table-list".to_string(),
                        parent_id: Some("table-pane".to_string()),
                        interactive: false,
                        kiosk_mode: kiosk,
                        text_left_offset: None,
                        text_len_chars: 0,
                        font_px: f64::from(geom.font_px),
                        char_w: f64::from(geom.char_w),
                        decimal_col: None,
                        probe_tag: None,
                        min_wcag,
                        min_apca_lc: min_apca,
                    },
                ),
            );

        let table_pane = div()
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .flex_1()
            .p(px(8.0))
            .gap(px(geom.gap))
            .bg(self.tokens.surface_raised.to_gpui_rgba())
            .border_1()
            .border_color(self.tokens.border_strong.to_gpui_hsla())
            .id("char-table")
            .role(Role::Table)
            .aria_label(self.table_panel.title())
            .aria_row_count(table_row_count.max(1))
            .aria_column_count(DISPLAY_COLUMNS.len())
            .track_focus(&self.table_focus)
            .on_key_down(cx.listener(Self::on_table_key_down))
            .child(header_row)
            .child(table_list_wrap)
            .child(layout_observer(
                sink.clone(),
                BoxRecordSpec {
                    id: "table-pane".to_string(),
                    parent_id: Some("right-column".to_string()),
                    interactive: false,
                    kiosk_mode: kiosk,
                    text_left_offset: None,
                    text_len_chars: 0,
                    font_px: f64::from(geom.font_px),
                    char_w: f64::from(geom.char_w),
                    decimal_col: None,
                    probe_tag: None,
                    min_wcag,
                    min_apca_lc: min_apca,
                },
            ));

        let right_column = div()
            .relative()
            .flex()
            .flex_col()
            .w(px(geom.table_pane_w))
            .h_full()
            .gap(px(geom.gap))
            .child(viewport_pane)
            .child(table_pane)
            .child(layout_observer(
                sink.clone(),
                BoxRecordSpec {
                    id: "right-column".to_string(),
                    parent_id: Some("workspace-body".to_string()),
                    interactive: false,
                    kiosk_mode: kiosk,
                    text_left_offset: None,
                    text_len_chars: 0,
                    font_px: f64::from(geom.font_px),
                    char_w: f64::from(geom.char_w),
                    decimal_col: None,
                    probe_tag: None,
                    min_wcag,
                    min_apca_lc: min_apca,
                },
            ));

        let workspace_body = div()
            .relative()
            .flex()
            .flex_row()
            .w_full()
            .flex_1()
            .gap(px(geom.gap))
            .child(tree_pane)
            .child(right_column)
            .child(layout_observer(
                sink.clone(),
                BoxRecordSpec {
                    id: "workspace-body".to_string(),
                    parent_id: Some("root-workspace".to_string()),
                    interactive: false,
                    kiosk_mode: kiosk,
                    text_left_offset: None,
                    text_len_chars: 0,
                    font_px: f64::from(geom.font_px),
                    char_w: f64::from(geom.char_w),
                    decimal_col: None,
                    probe_tag: None,
                    min_wcag,
                    min_apca_lc: min_apca,
                },
            ));

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .p(px(geom.pad))
            .gap(px(geom.gap))
            .bg(self.tokens.surface_base.to_gpui_rgba())
            .child(toolbar)
            .child(workspace_body)
            .child(layout_observer(
                sink,
                BoxRecordSpec {
                    id: "root-workspace".to_string(),
                    parent_id: None,
                    interactive: false,
                    kiosk_mode: kiosk,
                    text_left_offset: None,
                    text_len_chars: 0,
                    font_px: f64::from(geom.font_px),
                    char_w: f64::from(geom.char_w),
                    decimal_col: None,
                    probe_tag: None,
                    min_wcag,
                    min_apca_lc: min_apca,
                },
            ))
    }
}

/// Validates that a live `accesskit::TreeUpdate` exposes all six Metrology Maven container roles.
pub fn verify_tree_update_roles(update: &accesskit::TreeUpdate) -> Result<(), GpuiSpikeError> {
    let required = [
        (Role::Tree, "Tree"),
        (Role::TreeItem, "TreeItem"),
        (Role::Table, "Table"),
        (Role::RowHeader, "RowHeader"),
        (Role::ColumnHeader, "ColumnHeader"),
        (Role::Cell, "Cell"),
    ];
    for (role, name) in required {
        if !update.nodes.iter().any(|(_, node)| node.role() == role) {
            return Err(GpuiSpikeError::A11yMissingRole(format!("accesskit::TreeUpdate missing required role {name}")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::headless_platform::SpikeHarness;
    use crate::table100k::FIXTURE_SEED;
    use crate::theme::TokenBundle;
    use crate::viewport::sample_scene_digest;
    use gpui::AppContext as _;
    use std::path::Path;

    fn rect_inside(inner: Rect2d, outer: Rect2d) -> bool {
        inner.x + 1e-6 >= outer.x
            && inner.y + 1e-6 >= outer.y
            && (inner.x + inner.w) <= (outer.x + outer.w) + 1e-6
            && (inner.y + inner.h) <= (outer.y + outer.h) + 1e-6
    }

    fn test_spec(
        id: &str,
        text_left_offset: Option<f64>,
        text_len_chars: usize,
        font_px: f64,
        char_w: f64,
        decimal_col: Option<(String, f64)>,
        probe_tag: Option<&'static str>,
    ) -> BoxRecordSpec {
        BoxRecordSpec {
            id: id.to_string(),
            parent_id: None,
            interactive: false,
            kiosk_mode: false,
            text_left_offset,
            text_len_chars,
            font_px,
            char_w,
            decimal_col,
            probe_tag,
            min_wcag: 4.5,
            min_apca_lc: 75.0,
        }
    }

    #[test]
    fn text_bounds_unclamped_exposes_horizontal_and_vertical_clip() -> Result<(), GpuiSpikeError> {
        // Horizontal overflow: 12 chars * 8 px = 96 px starting at left_off=8 px inside 60 px wide box
        let narrow_rect = Rect2d { x: 10.0, y: 20.0, w: 60.0, h: 32.0 };
        let h_box = build_layout_box(narrow_rect, &test_spec("narrow", Some(8.0), 12, 14.0, 8.0, None, None));
        let tb_h = h_box.text_bounds.ok_or_else(|| GpuiSpikeError::Fixture("expected text_bounds".into()))?;
        assert_eq!(tb_h.x, 18.0);
        assert_eq!(tb_h.w, 96.0);
        assert!(tb_h.x + tb_h.w > narrow_rect.x + narrow_rect.w);
        assert!(!rect_inside(tb_h, narrow_rect), "horizontal overflow must extend outside rect for NS-LAY-CLIP");

        // Vertical overflow: 18 px font inside 12 px tall box -> ty = 20 + (12 - 18) * 0.5 = 17 < 20
        let short_rect = Rect2d { x: 10.0, y: 20.0, w: 200.0, h: 12.0 };
        let v_box = build_layout_box(short_rect, &test_spec("short", Some(8.0), 4, 18.0, 11.0, None, None));
        let tb_v = v_box.text_bounds.ok_or_else(|| GpuiSpikeError::Fixture("expected text_bounds".into()))?;
        assert_eq!(tb_v.h, 18.0);
        assert_eq!(tb_v.y, 17.0);
        assert!(tb_v.y < short_rect.y && tb_v.y + tb_v.h > short_rect.y + short_rect.h);
        assert!(!rect_inside(tb_v, short_rect), "vertical overflow must extend outside rect for NS-LAY-CLIP");

        // In-bounds normal button: exact padding-box coordinates without +1.0 border over-offset
        let normal_rect = Rect2d { x: 208.0, y: 20.0, w: 110.0, h: 32.0 };
        let ok_box = build_layout_box(normal_rect, &test_spec("ok", Some(10.0), 8, 14.0, 8.0, None, None));
        assert_eq!(ok_box.text_bounds, Some(Rect2d { x: 218.0, y: 29.0, w: 64.0, h: 14.0 }));
        assert!(ok_box.text_bounds.is_some_and(|tb| rect_inside(tb, normal_rect)));
        Ok(())
    }

    #[test]
    fn decimal_alignment_offset_aligns_up_to_5_and_exposes_overflow_jitter() -> Result<(), GpuiSpikeError> {
        let pad_left = 8.0_f32;
        let char_w = 8.0_f32;
        let expected_aligned = f64::from(pad_left) + 5.0 * f64::from(char_w);

        // All dot_idx <= 5 align identically to 0.0 px jitter.
        for sample in ["0.0000", "12.3456", "-0.0625", "201.0000", "-1234.5678"] {
            let (lp, dot_x) = decimal_alignment_offset(sample, pad_left, char_w);
            let dot_idx = sample
                .chars()
                .position(|c| c == '.')
                .ok_or_else(|| GpuiSpikeError::Fixture("sample missing '.'".into()))?;
            assert_eq!(dot_x, Some(expected_aligned), "sample {sample} should align to col 5");
            assert_eq!(f64::from(lp) + (dot_idx as f64) * f64::from(char_w), expected_aligned);
        }

        // dot_idx = 6 ("100000.0000") saturates shift_chars to 0 and MUST honestly report pad_left + 6 * char_w.
        let (lp6, dot6) = decimal_alignment_offset("100000.0000", pad_left, char_w);
        assert_eq!(lp6, pad_left);
        assert_eq!(dot6, Some(f64::from(pad_left) + 6.0 * f64::from(char_w)));

        // dot_idx = 7 ("-123456.7890") shifts further to pad_left + 7 * char_w.
        let (lp7, dot7) = decimal_alignment_offset("-123456.7890", pad_left, char_w);
        assert_eq!(lp7, pad_left);
        assert_eq!(dot7, Some(f64::from(pad_left) + 7.0 * f64::from(char_w)));

        // Non-decimal cells omit decimal_column.
        assert_eq!(decimal_alignment_offset("-", pad_left, char_w), (pad_left, None));
        assert_eq!(decimal_alignment_offset("42", pad_left, char_w), (pad_left, None));

        // Multi-byte UTF-8 prefix uses char index (3), not byte offset (4).
        let (lp_utf8, dot_utf8) = decimal_alignment_offset("\u{00b1}12.34", pad_left, char_w);
        assert_eq!(lp_utf8, pad_left + 2.0 * char_w);
        assert_eq!(dot_utf8, Some(expected_aligned));
        Ok(())
    }

    #[test]
    fn probe_region_never_silently_dropped_on_collapsed_box() -> Result<(), GpuiSpikeError> {
        let collapsed = Rect2d { x: 10.0, y: 10.0, w: 4.0, h: 4.0 };
        let spec = test_spec("tiny", Some(0.0), 4, 14.0, 8.0, None, Some("text"));
        let probe = build_probe_region(collapsed, &spec)
            .ok_or_else(|| GpuiSpikeError::Fixture("probe must not be silently dropped on collapsed box".into()))?;
        assert_eq!(probe.rect.w, 0.0);
        assert_eq!(probe.rect.h, 0.0);
        Ok(())
    }

    struct OverflowProbeView {
        sink: Rc<RefCell<CapturedFrameLayout>>,
    }

    impl Render for OverflowProbeView {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            self.sink.borrow_mut().clear();
            let char_w = 8.0_f32;
            let font_px = 14.0_f32;
            let (pad_a, dot_a) = decimal_alignment_offset("12.3456", 8.0, char_w);
            let (pad_b, dot_b) = decimal_alignment_offset("100000.0000", 8.0, char_w);
            let clip_text = "OverflowingLabel";

            div()
                .relative()
                .flex()
                .flex_col()
                .size_full()
                .child(
                    div()
                        .relative()
                        .flex()
                        .items_center()
                        .w(px(40.0))
                        .h(px(12.0))
                        .px(px(8.0))
                        .border_1()
                        .child(clip_text)
                        .child(layout_observer(
                            self.sink.clone(),
                            test_spec(
                                "clip-box",
                                Some(8.0),
                                clip_text.chars().count(),
                                f64::from(font_px),
                                f64::from(char_w),
                                None,
                                None,
                            ),
                        )),
                )
                .child(
                    div()
                        .relative()
                        .flex()
                        .items_center()
                        .w(px(160.0))
                        .h(px(32.0))
                        .pl(px(pad_a))
                        .border_1()
                        .child("12.3456")
                        .child(layout_observer(
                            self.sink.clone(),
                            test_spec(
                                "num-ok",
                                Some(f64::from(pad_a)),
                                7,
                                f64::from(font_px),
                                f64::from(char_w),
                                dot_a.map(|x| ("nominal".to_string(), x)),
                                None,
                            ),
                        )),
                )
                .child(
                    div()
                        .relative()
                        .flex()
                        .items_center()
                        .w(px(160.0))
                        .h(px(32.0))
                        .pl(px(pad_b))
                        .border_1()
                        .child("100000.0000")
                        .child(layout_observer(
                            self.sink.clone(),
                            test_spec(
                                "num-wide",
                                Some(f64::from(pad_b)),
                                11,
                                f64::from(font_px),
                                f64::from(char_w),
                                dot_b.map(|x| ("nominal".to_string(), x)),
                                None,
                            ),
                        )),
                )
        }
    }

    #[test]
    fn layout_observer_gpui_render_exposes_real_clip_and_tabular_jitter() -> Result<(), GpuiSpikeError> {
        let sink = Rc::new(RefCell::new(CapturedFrameLayout::default()));
        let sink_view = sink.clone();
        let mut harness = SpikeHarness::open(320.0, 160.0, 1.0, Rgb8 { r: 255, g: 255, b: 255 }, move |_w, cx| {
            cx.new(|_| OverflowProbeView { sink: sink_view })
        })?;
        harness.draw_frame()?;

        let captured = sink.borrow();
        let Some(clip_box) = captured.boxes.get("clip-box") else {
            return Err(GpuiSpikeError::Fixture("missing clip-box".into()));
        };
        let Some(tb) = clip_box.text_bounds else {
            return Err(GpuiSpikeError::Fixture("missing clip-box text_bounds".into()));
        };
        // Bordered 40x12 div -> padding box is 38x10; 16*8=128 px text at 14 px height overflows both axes!
        assert!(!rect_inside(tb, clip_box.rect), "real GPUI layout_observer must expose NS-LAY-CLIP");
        assert!(tb.x + tb.w > clip_box.rect.x + clip_box.rect.w);
        assert!(tb.y < clip_box.rect.y && tb.y + tb.h > clip_box.rect.y + clip_box.rect.h);

        let Some(a_x) = captured.boxes.get("num-ok").and_then(|b| b.decimal_column.as_ref()).map(|(_, x)| *x) else {
            return Err(GpuiSpikeError::Fixture("missing num-ok decimal_column".into()));
        };
        let Some(b_x) = captured.boxes.get("num-wide").and_then(|b| b.decimal_column.as_ref()).map(|(_, x)| *x) else {
            return Err(GpuiSpikeError::Fixture("missing num-wide decimal_column".into()));
        };
        assert!(
            (b_x - a_x - 8.0).abs() < 1e-6,
            "dot_idx=6 must shift decimal_column.x by +8.0 px, got a={a_x} b={b_x}"
        );
        Ok(())
    }

    #[test]
    fn gpui_table_render_and_accesskit_escape_hostile_c6_text() -> Result<(), GpuiSpikeError> {
        let tokens_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../design/tokens");
        let bundle = TokenBundle::load_from_dir(&tokens_dir)?;
        let tokens = bundle.theme(ThemeId::Light)?.clone();
        let geom = workspace_geometry(&tokens, 100);
        let tree = ElementTree::parse("1\t0\troot\tok\tPart\n")?;
        let mut table = CharTable::generate(FIXTURE_SEED, 2)?;
        if let Some(row) = table.get_mut(1) {
            row.characteristic = "Diam\u{202e}eter\u{200b}".to_string();
        }
        let viewport = FidRenderViewport::new_headless(None)?;
        let scene0 = sample_scene_digest(1);

        let mut harness =
            SpikeHarness::open(geom.win_w as f32, geom.win_h as f32, 1.0, tokens.surface_base, move |_window, cx| {
                cx.new(|cx| SpikeWorkspaceView::new(tokens, 100, viewport, scene0, tree, table, cx))
            })?;

        let update =
            harness.last_tree_update().ok_or_else(|| GpuiSpikeError::A11yMissingRole("missing TreeUpdate".into()))?;
        let mut saw_escaped_cell = false;
        for (_, node) in &update.nodes {
            if let Some(label) = node.label() {
                assert!(
                    !label.contains('\u{202e}') && !label.contains('\u{200b}'),
                    "raw C6 char leaked in label: {label:?}"
                );
            }
            if let Some(val) = node.value() {
                assert!(!val.contains('\u{202e}') && !val.contains('\u{200b}'), "raw C6 char leaked in value: {val:?}");
                if val == "Diam\\u{202e}eter\\u{200b}" {
                    saw_escaped_cell = true;
                }
            }
        }
        assert!(saw_escaped_cell, "expected C6-escaped characteristic cell in live AccessKit TreeUpdate");

        let debug_json = harness.debug_a11y_tree_json()?;
        assert!(!debug_json.contains('\u{202e}') && !debug_json.contains('\u{200b}'));
        assert!(debug_json.contains("Diam\\\\u{202e}eter\\\\u{200b}"));

        let _img = harness.render_to_image()?;
        Ok(())
    }
}
