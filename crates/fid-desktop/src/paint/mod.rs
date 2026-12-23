//! Panel layout and painter (spec node `VIZ.SHELL.DOCK.PAINT`).
//!
//! [`paint_window`] splits a window by its dock tree, draws a tab strip for every leaf, and lays
//! out the `UiNode`s of each visible panel by their role. Colours come from the theme tokens
//! only. The result holds the pixels, the regions that take the pointer, and the rectangle of
//! every widget for the accessibility tree.

pub mod canvas;
pub mod font;
mod node;
mod signs;
mod table;

pub use canvas::{Canvas, Rect};
pub use font::{Face, Fonts};
pub(crate) use node::LINES;

use crate::DesktopError;
use fid_shell::{DockTree, PanelId, Rgb8, SplitAxis, ThemeTokens, UiNode, UiStyleToken};
use fid_types::CommandId;
use std::collections::{BTreeMap, BTreeSet};

/// What a pointer press on a region means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// An interactive widget of a panel.
    Widget { id: String, command: Option<CommandId> },
    /// The mark that opens and closes a tree item.
    Expand(String),
    /// The tab of a panel.
    Tab(PanelId),
    /// The window around an open dialog.
    Outside,
    /// An action that cannot run now, with the reason in words, and its widget.
    Locked { why: String, id: String },
    /// What the window says about the last action. Nothing under it takes the pointer.
    Notice,
}

/// A visible region that takes the pointer.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub panel: Option<PanelId>,
    pub target: Target,
    pub rect: Rect,
}

/// Where the sentence about the last action stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stands {
    /// At the control that was pressed.
    AtControl,
    /// The same, but below the buttons of the view, because the next step can be one of them.
    ClearOfView,
    /// At a place in the 3D view, in its pixels.
    InView([f32; 2]),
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
    /// What stands in the hint beside the pointer.
    pub hint: Option<String>,
    /// The widget with the keyboard focus, where it stands in its panel, also when it is scrolled away.
    focus: Option<(PanelId, Rect)>,
}

impl Frame {
    /// The panel in which the focus is not wholly in view, and how far it must scroll for that.
    pub(crate) fn focus_is_off(&self) -> Option<(PanelId, f32)> {
        let (id, at) = self.focus.as_ref()?;
        let body = self.panels.get(id)?.body;
        let (above, below) = (at.y - body.y, at.bottom() - body.bottom());
        let by = if above < 0. || at.h > body.h { above } else { below.max(0.) };
        (by != 0.).then(|| (id.clone(), by))
    }
    /// The topmost region at a point.
    pub fn hit(&self, x: f32, y: f32) -> Option<&Hit> {
        self.hits.iter().rev().find(|h| h.rect.contains(x, y))
    }
    /// The visible panel body at a point.
    pub fn panel_at(&self, x: f32, y: f32) -> Option<&PanelId> {
        self.panels.iter().find(|(_, p)| p.body.contains(x, y)).map(|(id, _)| id)
    }
}

/// How the 3D view fills a colour of a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pattern {
    Plain,
    /// Beyond the range of the map.
    Hatched,
    /// Chequered with this second colour.
    NoData(Rgb8),
    /// Outside the tolerance limits: crossed lines, dark with a light edge.
    Crossed([Rgb8; 2]),
}

/// The content of one panel.
#[derive(Debug, Clone, Default)]
pub struct PanelContent {
    pub title: String,
    pub nodes: Vec<UiNode>,
    /// Scroll offset in physical pixels.
    pub scroll: [f32; 2],
    /// Colour samples before texts, by widget ID, and their patterns. They come from
    /// the data, not from the theme.
    pub samples: BTreeMap<String, (Rgb8, Pattern)>,
    /// Buttons that are drawn as a row of columns, by widget ID: a name, and two texts beside it. The
    /// label stays the whole sentence for whoever does not see it.
    pub rows: BTreeMap<String, [String; 3]>,
}

/// How a window is drawn.
#[derive(Debug, Clone, Copy)]
pub struct Look<'a> {
    pub tokens: &'a ThemeTokens,
    /// Physical pixels per logical pixel, the user's scale included.
    pub scale: f32,
    /// The widget with the keyboard focus.
    pub focus: Option<&'a str>,
    /// Whether all of its text is marked.
    pub whole: bool,
    /// The widget under the pointer.
    pub hover: Option<&'a str>,
    /// The names in the project, so that one that is cut can still be told from the others.
    pub names: &'a [String],
    /// For the hint under the pointer: the technical words behind the plain ones, by what is shown, and what else
    /// there is to say about a control, by its ID.
    pub originals: &'a BTreeMap<String, String>,
    /// What is at the place of the 3D view on which the pointer rests, in the pixels of the view.
    pub rest: Option<(&'a str, [f32; 2])>,
}

/// What a window shows, from the bottom up.
#[derive(Debug, Clone, Copy)]
pub struct Layers<'a> {
    pub dock: Option<&'a DockTree>,
    pub panels: &'a BTreeMap<PanelId, PanelContent>,
    /// The bar above the panels.
    pub top: &'a [UiNode],
    /// The bar below them.
    /// The bar at the bottom, which keeps its height while it has nothing to say.
    pub status: Option<&'a [UiNode]>,
    /// A panel over the others. While it is open, nothing under it takes the pointer.
    pub dialog: Option<(&'a PanelId, &'a PanelContent)>,
    /// What is said about the last action, over everything else, and the control that was pressed.
    pub notice: Option<(&'a PanelId, &'a PanelContent, Option<&'a str>, Stands)>,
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

/// Takes the unit choices and pick buttons of a form out of its nodes, by the field they are for.
/// The form emits them after all fields, as `<panel>/unit/<field>` and `<panel>/ctrl/pick/<field>`.
fn take_beside(nodes: &mut Vec<UiNode>, panel: &str) -> BTreeMap<String, Vec<UiNode>> {
    let mut fields = Vec::new();
    nodes.iter().for_each(|n| table::leaves(n, &mut fields));
    let fields: std::collections::BTreeSet<String> = fields.iter().map(|n| n.widget_id.clone()).collect();
    let mut out: BTreeMap<String, Vec<UiNode>> = BTreeMap::new();
    nodes.retain(|node| {
        let rest = node.widget_id.strip_prefix(panel).unwrap_or_default();
        let field = ["/unit/", "/ctrl/pick/"].iter().find_map(|p| rest.strip_prefix(p));
        let owner = field.map(|f| format!("{panel}/{f}")).filter(|f| fields.contains(f));
        match owner {
            Some(owner) => {
                out.entry(owner).or_default().push(node.clone());
                false
            }
            None => true,
        }
    });
    out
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
    focus: Option<(PanelId, Rect)>,
    /// Whether no text of the list being drawn may be cut.
    whole: bool,
    /// Horizontal scroll of the panel being drawn, for its tables.
    scroll_x: f32,
    /// The widest content of the panel being drawn.
    widest: f32,
    /// Chips of the tree being drawn show their sign only.
    short_chips: bool,
    /// The right end of the colour keys drawn so far.
    beside_keys: f32,
    /// Fields are drawn under their names, as in a form.
    named_fields: bool,
    /// The panel is one column in the middle, for a window with nothing else in it.
    column: bool,
    /// Its first heading was drawn.
    greeted: bool,
    /// [`PanelContent::rows`] of the panel being drawn.
    rows: BTreeMap<String, [String; 3]>,
    /// Controls that belong to a form field, by the ID of the field. They stand at its right end.
    beside: BTreeMap<String, Vec<UiNode>>,
    /// The text being drawn is a status of the application, so a sign in brackets before it is drawn as
    /// one. A name in a project that begins so stays as it is.
    signed: bool,
    /// The form fields with an entry that is missing or wrong.
    wrong: BTreeSet<String>,
    /// What the hint under the pointer says, and where: a text that was cut, whole, and the technical words
    /// behind plain ones.
    cut: Vec<(Rect, String)>,
    hinted: Option<String>,
}

impl Painter<'_> {
    fn colour(&self, token: UiStyleToken) -> Rgb8 {
        self.look.tokens.color_of(token)
    }

    /// Records where a widget is, and that it takes the pointer.
    fn place(&mut self, node: &UiNode, rect: Rect, clip: Rect) {
        if self.look.focus == Some(node.widget_id.as_str()) {
            self.focus = self.panel.clone().map(|panel| (panel, rect));
        }
        let seen = rect.intersect(clip);
        if seen.is_empty() {
            return;
        }
        self.bounds.insert(node.widget_id.clone(), seen);
        if let (true, Some(why)) = (node.ax.disabled, &node.ax.description) {
            self.hits.push(Hit {
                panel: self.panel.clone(),
                target: Target::Locked { why: why.clone(), id: node.widget_id.clone() },
                rect: seen,
            });
        } else if node.interactive && !node.ax.disabled && !node.is_viewport_slot {
            self.hits.push(Hit {
                panel: self.panel.clone(),
                target: Target::Widget { id: node.widget_id.clone(), command: node.ax.command.clone() },
                rect: seen,
            });
        }
    }

    /// Text on one line, centred in the height of `rect` and cut with an ellipsis.
    fn label(&mut self, text: &str, face: Face, px: f32, rect: Rect, colour: Rgb8, clip: Rect) {
        let most = rect.w + 0.5;
        let was = self.look.originals.get(text);
        let shown = if self.fonts.width(face, px, text) <= most {
            self.cut.extend(was.map(|was| (rect.intersect(clip), was.clone())));
            text.to_string()
        } else {
            let whole = was.map_or_else(|| text.to_string(), |was| format!("{text} ({was})"));
            self.cut.push((rect.intersect(clip), whole));
            let fonts = &*self.fonts;
            crate::names::cut(text, self.look.names, fonts.dots(face), |t| fonts.width(face, px, t) <= most)
        };
        let (ascent, descent) = self.fonts.line(face, px);
        let y = rect.y + (rect.h - ascent - descent) / 2.;
        let sign = signs::sign(&shown).filter(|_| self.signed);
        let mut x = rect.x;
        if let Some(sign) = sign {
            let (w, side) = (self.fonts.width(face, px, sign), px.round());
            let square = Rect::new(x + ((w - side) / 2.).round(), (rect.y + (rect.h - side) / 2.).round(), side, side);
            signs::draw(&mut self.canvas, sign, square, colour, clip);
            x += w;
        }
        let rest = shown.strip_prefix(sign.unwrap_or_default()).unwrap_or(&shown);
        self.fonts.draw(&mut self.canvas, face, px, [x, y], rest, colour, clip);
    }

    fn leaf(
        &mut self,
        tabs: &[PanelId],
        active: usize,
        rect: Rect,
        panels: &BTreeMap<PanelId, PanelContent>,
    ) -> Placed {
        let d = self.dims;
        if let ([id], Some(panel)) = (tabs, tabs.first().and_then(|id| panels.get(id))) {
            if id.as_str() == crate::start::START_PANEL_ID {
                return self.alone(id, panel, rect);
            }
        }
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

    /// The start screen: nothing is beside it, so it needs no tab.
    fn alone(&mut self, id: &PanelId, panel: &PanelContent, rect: Rect) -> Placed {
        let raised = self.colour(UiStyleToken::SurfaceRaised);
        self.canvas.fill(rect, raised, rect);
        self.bounds.insert(id.as_str().to_string(), rect);
        self.panel = Some(id.clone());
        (self.named_fields, self.column, self.greeted) = (true, true, false);
        self.rows = panel.rows.clone();
        let content = self.panel(panel, rect);
        (self.named_fields, self.column) = (false, false);
        self.rows.clear();
        self.panel = None;
        Placed { rect, body: rect, content }
    }

    /// A panel in a box at the top centre of the window, as tall as its content if that fits.
    fn dialog(&mut self, id: &PanelId, content: &PanelContent, window: Rect) -> Placed {
        let d = self.dims;
        let w = (640. * d.unit).min(window.w - 4. * d.pad).max(0.).round();
        let most = Rect::new(((window.w - w) / 2.).round(), 3. * d.row, w, (window.h - 5. * d.row).max(d.row));
        let mut content = content.clone();
        self.beside = take_beside(&mut content.nodes, id.as_str());
        let errors = format!("{id}/error/");
        let wrong = content.nodes.iter().filter_map(|n| n.widget_id.strip_prefix(&errors));
        self.wrong = wrong.map(|field| format!("{id}/{field}")).collect();
        let content = &content;
        // The first pass measures; nothing it draws or places is kept.
        let kept = (self.canvas.clone(), self.hits.clone(), self.bounds.clone(), self.viewports.len());
        self.panel = Some(id.clone());
        self.named_fields = true;
        let tall = self.panel(content, most)[1];
        (self.canvas, self.hits, self.bounds) = (kept.0, kept.1, kept.2);
        self.viewports.truncate(kept.3);

        self.hits.push(Hit { panel: None, target: Target::Outside, rect: window });
        let rect = Rect { h: tall.min(most.h).round(), ..most };
        let (edge, under) = (self.colour(UiStyleToken::BorderStrong), self.colour(UiStyleToken::SurfaceRaised));
        self.canvas.fill(rect.inset(-2. * d.unit), edge, window);
        self.canvas.fill(rect, under, window);
        let size = self.panel(content, rect);
        self.named_fields = false;
        self.beside.clear();
        self.wrong.clear();
        self.panel = None;
        self.bounds.insert(id.as_str().to_string(), rect);
        Placed { rect, body: rect, content: size }
    }

    /// A box right below the control or the place that was pressed, or above it where there is no room. Where it
    /// tells an outcome, it leaves the buttons at the top of the view free.
    fn notice(&mut self, id: &PanelId, content: &PanelContent, near: Option<&str>, stands: Stands, window: Rect) {
        let d = self.dims;
        let w = (420. * d.unit).min(window.w - 4. * d.pad).max(0.).round();
        // The keys act on what has the focus. A control that is gone or scrolled away has no place.
        let near = [near, self.look.focus].into_iter().flatten().find_map(|id| self.bounds.get(id).copied());
        let near = near.unwrap_or(Rect::new((window.w - w) / 2., d.row, w, d.row));
        // Beside the ring that marks the place, which stays free.
        let ring = 14. * d.unit;
        let near = match (stands, self.viewports.first()) {
            (Stands::InView([x, y]), Some(view)) => {
                Rect::new(view.rect.x + x - ring, view.rect.y + y - ring, 2. * ring, 2. * ring)
            }
            _ => near,
        };
        let x = near.x.min(window.right() - w - 2. * d.pad).max(2. * d.pad).round();
        let kept = (self.canvas.clone(), self.hits.clone(), self.bounds.clone());
        self.panel = Some(id.clone());
        let h = self.panel(content, Rect::new(x, 0., w, window.h))[1].min(window.h).round();
        (self.canvas, self.hits, self.bounds) = kept;
        let below = near.bottom() + 4. * d.unit;
        let above = (near.y - h - 4. * d.unit).max(0.);
        let mut y = if below + h <= window.bottom() { below } else { above };
        let most = y + 4. * d.row;
        let covered = |y: f32| {
            let is_under = |r: &Rect| r.x < x + w && r.right() > x && r.y < y + h && r.bottom() > y;
            let buttons = self.hits.iter().filter(|hit| {
                matches!(&hit.target, Target::Widget { id, .. } if id.starts_with("viz.viewport/"))
                    && hit.rect.h < 2. * d.row
                    && is_under(&hit.rect)
            });
            buttons.map(|hit| hit.rect.bottom()).reduce(f32::min)
        };
        while let Some(bottom) = covered(y).filter(|_| stands == Stands::ClearOfView && y >= below) {
            let next = bottom + 4. * d.unit;
            if next <= y || next > most || next + h > window.bottom() {
                break;
            }
            y = next;
        }
        // Beside the key, where there is room: its title says what the colours are.
        let key = self.bounds.get("viz.viewport/key").filter(|k| k.y < y + h && k.bottom() > y && k.right() > x);
        let beside = key.map(|k| k.right() + 4. * d.unit).filter(|right| right + w + 2. * d.pad <= window.right());
        let x = beside.filter(|_| stands != Stands::AtControl).unwrap_or(x);
        let rect = Rect::new(x, y.min(window.bottom() - h).max(0.).round(), w, h);
        let (edge, under) = (self.colour(UiStyleToken::BorderStrong), self.colour(UiStyleToken::SurfaceRaised));
        self.canvas.fill(rect.inset(-2. * d.unit), edge, window);
        self.canvas.fill(rect, under, window);
        // Its button lies over it.
        self.hits.push(Hit { panel: None, target: Target::Notice, rect });
        self.panel(content, rect);
        self.panel = None;
        self.bounds.insert(id.as_str().to_string(), rect);
    }

    /// What there is to say about the text under the pointer, below it.
    fn tip(&mut self, window: Rect) {
        let Some(at) = self.look.hover.and_then(|id| self.bounds.get(id)).copied() else { return };
        let within =
            |r: &Rect| r.y >= at.y - 1. && r.bottom() <= at.bottom() + 1. && r.x >= at.x - 1. && r.x < at.right();
        let more = self.look.hover.and_then(|id| self.look.originals.get(id));
        let cut = self.cut.iter().rfind(|(r, _)| within(r)).map(|(_, text)| text);
        let Some(text) = more.or(cut).cloned() else { return };
        self.hint(&text, at, window);
    }

    /// The words about the place on which the pointer rests, clear of the pointer.
    fn rest(&mut self, window: Rect) {
        let Some(((said, [x, y]), slot)) = self.look.rest.zip(self.viewports.first().map(|v| v.rect)) else { return };
        let reach = (16. * self.dims.unit).round();
        let at = Rect::new(slot.x + x + reach, slot.y + y - reach / 2., 1., reach * 1.5);
        self.hint(said, at, window);
    }

    /// A text in a box below something, or above it where there is no room.
    fn hint(&mut self, text: &str, at: Rect, window: Rect) {
        self.hinted = Some(text.to_string());
        let d = self.dims;
        let most = (window.w - 4. * d.pad).max(0.);
        let lines = self.fonts.lines(Face::Regular, d.font, text, most);
        let wide = lines.iter().map(|l| self.fonts.width(Face::Regular, d.font, l)).fold(0., f32::max).min(most);
        let (w, h) = (wide + 2. * d.pad, lines.len() as f32 * d.line + d.pad);
        let x = at.x.min(window.right() - w - d.pad).max(d.pad).round();
        let below = at.bottom() + 2. * d.unit;
        let y = if below + h <= window.bottom() { below } else { (at.y - h - 2. * d.unit).max(0.) }.round();
        let rect = Rect::new(x, y, w.round(), h.round());
        let [edge, under, ink] = [UiStyleToken::BorderStrong, UiStyleToken::SurfaceRaised, UiStyleToken::TextPrimary]
            .map(|t| self.colour(t));
        self.canvas.fill(rect.inset(-d.unit), edge, window);
        self.canvas.fill(rect, under, window);
        for (i, line) in lines.iter().enumerate() {
            let at = [rect.x + d.pad, rect.y + d.pad / 2. + i as f32 * d.line];
            self.fonts.draw(&mut self.canvas, Face::Regular, d.font, at, line, ink, rect);
        }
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
    layers: Layers<'_>,
) -> Result<Frame, DesktopError> {
    let Layers { dock, panels, top, status, dialog, notice } = layers;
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
        focus: None,
        whole: false,
        scroll_x: 0.,
        widest: 0.,
        short_chips: false,
        beside_keys: 0.,
        named_fields: false,
        column: false,
        greeted: false,
        rows: BTreeMap::new(),
        beside: BTreeMap::new(),
        wrong: BTreeSet::new(),
        signed: false,
        cut: Vec::new(),
        hinted: None,
    };
    let mut area = window;
    if !top.is_empty() {
        let h = p.strip(top, Rect { h: dims.row + dims.pad, ..window });
        area = Rect { y: h, h: (area.h - h).max(0.), ..area };
    }
    if let Some(status) = status {
        let h = (dims.row + dims.unit * 2.).min(area.h);
        p.strip(status, Rect { y: window.bottom() - h, h, ..window });
        area.h -= h;
    }
    let mut placed = BTreeMap::new();
    if let Some(tree) = dock {
        p.tree(tree, area, panels, &mut placed);
    }
    if let Some((id, content)) = dialog {
        let rect = p.dialog(id, content, window);
        placed.insert(id.clone(), rect);
    }
    if let Some(rect) = look.focus.and_then(|id| p.bounds.get(id)).copied() {
        let ring = p.colour(UiStyleToken::FocusRing);
        p.canvas.frame(rect, 2. * dims.unit, ring, window);
        // A filled button has the colour of the ring, so there is a light line between them.
        let apart = p.colour(UiStyleToken::SurfaceRaised);
        p.canvas.frame(rect.inset(2. * dims.unit), dims.unit.max(1.), apart, window);
    }
    p.tip(window);
    p.rest(window);
    if let Some((id, content, near, stands)) = notice {
        p.notice(id, content, near, stands, window);
    }
    Ok(Frame {
        canvas: p.canvas,
        hits: p.hits,
        bounds: p.bounds,
        viewports: p.viewports,
        panels: placed,
        hint: p.hinted,
        focus: p.focus,
    })
}
