//! Panel layout and painter (spec node `VIZ.SHELL.DOCK.PAINT`).
//!
//! [`paint_window`] splits a window by its dock tree, draws a tab strip for every leaf, and lays
//! out the `UiNode`s of each visible panel by their role. Colours come from the theme tokens
//! only. The result holds the pixels, the regions that take the pointer, and the rectangle of
//! every widget for the accessibility tree.

pub mod canvas;
pub mod font;
mod node;
mod table;

pub use canvas::{Canvas, Rect};
pub use font::{Face, Fonts};

use crate::DesktopError;
use fid_shell::{DockTree, PanelId, Rgb8, SplitAxis, ThemeTokens, UiNode, UiStyleToken};
use fid_types::CommandId;
use std::collections::BTreeMap;

/// What a pointer press on a region means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// An interactive widget of a panel.
    Widget { id: String, command: Option<CommandId> },
    /// The mark that opens and closes a tree item.
    Expand(String),
    /// The tab of a panel.
    Tab(PanelId),
}

/// A visible region that takes the pointer.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub panel: Option<PanelId>,
    pub target: Target,
    pub rect: Rect,
}

/// Where a 3D view shows through the canvas.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewportSlot {
    pub panel: PanelId,
    pub widget: String,
    pub rect: Rect,
}

/// The placement of one panel.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Placed {
    /// The leaf: tab strip and body.
    pub rect: Rect,
    /// The part under the tab strip.
    pub body: Rect,
    /// The size of the panel's content, to limit its scrolling.
    pub content: [f32; 2],
}

/// One painted window.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub canvas: Canvas,
    pub hits: Vec<Hit>,
    /// The visible rectangle of each drawn widget, by widget ID.
    pub bounds: BTreeMap<String, Rect>,
    pub viewports: Vec<ViewportSlot>,
    pub panels: BTreeMap<PanelId, Placed>,
}

impl Frame {
    /// The topmost region at a point.
    pub fn hit(&self, x: f32, y: f32) -> Option<&Hit> {
        self.hits.iter().rev().find(|h| h.rect.contains(x, y))
    }
    /// The visible panel body at a point.
    pub fn panel_at(&self, x: f32, y: f32) -> Option<&PanelId> {
        self.panels.iter().find(|(_, p)| p.body.contains(x, y)).map(|(id, _)| id)
    }
}

/// The content of one panel.
#[derive(Debug, Clone, Default)]
pub struct PanelContent {
    pub title: String,
    pub nodes: Vec<UiNode>,
    /// Scroll offset in physical pixels.
    pub scroll: [f32; 2],
}

/// How a window is drawn.
#[derive(Debug, Clone, Copy)]
pub struct Look<'a> {
    pub tokens: &'a ThemeTokens,
    /// Physical pixels per logical pixel, the user's scale included.
    pub scale: f32,
    /// The widget with the keyboard focus.
    pub focus: Option<&'a str>,
    /// The widget under the pointer.
    pub hover: Option<&'a str>,
}

/// Sizes in physical pixels.
#[derive(Debug, Clone, Copy)]
struct Dims {
    /// One logical pixel.
    unit: f32,
    font: f32,
    /// Height of a line that takes the pointer.
    row: f32,
    /// Height of a line of text.
    line: f32,
    pad: f32,
    gap: f32,
}

impl Dims {
    fn of(look: &Look<'_>) -> Self {
        let s = look.scale;
        let size = |role: &str| look.tokens.type_scale.get(role).map(|t| t.font_size_px);
        let font = (size("type.body").unwrap_or(14.) * s).max(6.);
        let row = (look.tokens.target_min_px * s).max(font * 1.6).round();
        Self { unit: s, font, row, line: (font * 1.5).round(), pad: (8. * s).round(), gap: (6. * s).round() }
    }
}

struct Painter<'a> {
    fonts: &'a mut Fonts,
    look: Look<'a>,
    dims: Dims,
    canvas: Canvas,
    hits: Vec<Hit>,
    bounds: BTreeMap<String, Rect>,
    viewports: Vec<ViewportSlot>,
    panel: Option<PanelId>,
    /// Horizontal scroll of the panel being drawn, for its tables.
    scroll_x: f32,
    /// The widest content of the panel being drawn.
    widest: f32,
    /// Chips of the tree being drawn show their sign only.
    short_chips: bool,
}

impl Painter<'_> {
    fn colour(&self, token: UiStyleToken) -> Rgb8 {
        self.look.tokens.color_of(token)
    }

    /// Records where a widget is, and that it takes the pointer.
    fn place(&mut self, node: &UiNode, rect: Rect, clip: Rect) {
        let seen = rect.intersect(clip);
        if seen.is_empty() {
            return;
        }
        self.bounds.insert(node.widget_id.clone(), seen);
        if node.interactive && !node.ax.disabled && !node.is_viewport_slot {
            self.hits.push(Hit {
                panel: self.panel.clone(),
                target: Target::Widget { id: node.widget_id.clone(), command: node.ax.command.clone() },
                rect: seen,
            });
        }
    }

    /// Text on one line, centred in the height of `rect` and cut with an ellipsis.
    fn label(&mut self, text: &str, face: Face, px: f32, rect: Rect, colour: Rgb8, clip: Rect) {
        let shown = self.fonts.fit(face, px, text, rect.w + 0.5);
        let (ascent, descent) = self.fonts.line(face, px);
        let y = rect.y + (rect.h - ascent - descent) / 2.;
        self.fonts.draw(&mut self.canvas, face, px, [rect.x, y], &shown, colour, clip);
    }

    fn leaf(
        &mut self,
        tabs: &[PanelId],
        active: usize,
        rect: Rect,
        panels: &BTreeMap<PanelId, PanelContent>,
    ) -> Placed {
        let d = self.dims;
        let strip = Rect::new(rect.x, rect.y, rect.w, d.row.min(rect.h));
        let body = Rect::new(rect.x, strip.bottom(), rect.w, (rect.h - strip.h).max(0.));
        let (base, raised) = (self.colour(UiStyleToken::SurfaceBase), self.colour(UiStyleToken::SurfaceRaised));
        self.canvas.fill(strip, base, rect);
        self.canvas.fill(body, raised, rect);
        let mut x = rect.x;
        for (i, id) in tabs.iter().enumerate() {
            let title = panels.get(id).map_or(id.as_str(), |p| p.title.as_str());
            let on = i == active;
            let face = if on { Face::Bold } else { Face::Regular };
            let w = (self.fonts.width(face, d.font, title) + 3. * d.pad).ceil().min((rect.right() - x).max(0.));
            let tab = Rect::new(x, strip.y, w, strip.h);
            if on {
                self.canvas.fill(tab, raised, rect);
                let mark = self.colour(UiStyleToken::BrandAccent);
                self.canvas.fill(Rect::new(x, strip.y, w, (2. * d.unit).max(1.)), mark, rect);
            }
            let ink = self.colour(if on { UiStyleToken::TextPrimary } else { UiStyleToken::TextSecondary });
            let inner = Rect::new(x + 1.5 * d.pad, tab.y, (w - 3. * d.pad).max(0.), tab.h);
            self.label(title, face, d.font, inner, ink, tab);
            if !tab.is_empty() {
                self.hits.push(Hit { panel: Some(id.clone()), target: Target::Tab(id.clone()), rect: tab });
                self.bounds.insert(id.as_str().to_string(), if on { rect } else { tab });
            }
            x += w;
        }
        let mut content = [0.; 2];
        if let Some((id, panel)) = tabs.get(active).and_then(|id| panels.get_key_value(id)) {
            self.panel = Some(id.clone());
            content = self.panel(panel, body);
            self.panel = None;
        }
        Placed { rect, body, content }
    }

    fn tree(
        &mut self,
        tree: &DockTree,
        rect: Rect,
        panels: &BTreeMap<PanelId, PanelContent>,
        out: &mut BTreeMap<PanelId, Placed>,
    ) {
        match tree {
            DockTree::Leaf { tabs, active } => {
                let placed = self.leaf(tabs, *active, rect, panels);
                if let Some(id) = tabs.get(*active) {
                    out.insert(id.clone(), placed);
                }
            }
            DockTree::Split { axis, ratio_bps, first, second } => {
                let gap = (4. * self.dims.unit).round().max(1.);
                let part = f32::from(*ratio_bps) / 10_000.;
                let (a, b) = match axis {
                    SplitAxis::Horizontal => {
                        let w = ((rect.w - gap) * part).round().max(0.);
                        let x = rect.x + w + gap;
                        (Rect { w, ..rect }, Rect { x, w: (rect.right() - x).max(0.), ..rect })
                    }
                    SplitAxis::Vertical => {
                        let h = ((rect.h - gap) * part).round().max(0.);
                        let y = rect.y + h + gap;
                        (Rect { h, ..rect }, Rect { y, h: (rect.bottom() - y).max(0.), ..rect })
                    }
                };
                self.tree(first, a, panels, out);
                self.tree(second, b, panels, out);
            }
        }
    }
}

/// Paints a window of `size` physical pixels: `top` above the dock area, `status` below it.
pub fn paint_window(
    fonts: &mut Fonts,
    look: Look<'_>,
    size: [u32; 2],
    dock: Option<&DockTree>,
    panels: &BTreeMap<PanelId, PanelContent>,
    top: &[UiNode],
    status: &[UiNode],
) -> Result<Frame, DesktopError> {
    let dims = Dims::of(&look);
    let canvas = Canvas::new(size[0], size[1], look.tokens.color_of(UiStyleToken::SurfaceSunken))?;
    let window = canvas.bounds();
    let mut p = Painter {
        fonts,
        look,
        dims,
        canvas,
        hits: Vec::new(),
        bounds: BTreeMap::new(),
        viewports: Vec::new(),
        panel: None,
        scroll_x: 0.,
        widest: 0.,
        short_chips: false,
    };
    let mut area = window;
    if !top.is_empty() {
        let h = p.strip(top, Rect { h: dims.row + dims.pad, ..window });
        area = Rect { y: h, h: (area.h - h).max(0.), ..area };
    }
    if !status.is_empty() {
        let h = (dims.row + dims.unit * 2.).min(area.h);
        p.strip(status, Rect { y: window.bottom() - h, h, ..window });
        area.h -= h;
    }
    let mut placed = BTreeMap::new();
    if let Some(tree) = dock {
        p.tree(tree, area, panels, &mut placed);
    }
    if let Some(rect) = look.focus.and_then(|id| p.bounds.get(id)).copied() {
        let ring = p.colour(UiStyleToken::FocusRing);
        p.canvas.frame(rect, 2. * dims.unit, ring, window);
    }
    Ok(Frame { canvas: p.canvas, hits: p.hits, bounds: p.bounds, viewports: p.viewports, panels: placed })
}
